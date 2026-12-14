//! Ray casts against the block grid of a [`BWorld`], without meshes.
//!
//! Unlike [picking](crate::picking), which tests the rendered chunk meshes
//! under the pointer, these casts read the blocks in the loaded chunks
//! directly. They work on headless servers, on chunks that have not been
//! meshed yet, and for any ray, not only the pointer's.
//!
//! Rays are given in the world's local space, where one unit is one block and
//! block `(x, y, z)` spans `(x, y, z)` to `(x + 1, y + 1, z + 1)`. Use
//! [`BRayCast::cast_global_ray`] or the camera helpers for rays in Bevy's
//! global space.
//!
//! ```no_run
//! # use bevy::prelude::*;
//! # use bones_cubed_world::raycast::{BRayCast, RayCastMode, RayCastSettings};
//! fn look_down(raycast: BRayCast, world: Single<Entity, With<bones_cubed_world::world::BWorld>>) {
//!     let ray = Ray3d::new(Vec3::new(0.5, 20.0, 0.5), Dir3::NEG_Y);
//!     let settings = RayCastSettings::default()
//!         .with_mode(RayCastMode::Grid)
//!         .with_max_distance(32.0);
//!     if let Ok(hits) = raycast.cast_ray(*world, ray, &settings)
//!         && let Some(hit) = hits.first()
//!     {
//!         info!("Ground at {} ({:?} face)", hit.pos, hit.face);
//!     }
//! }
//! ```

use bevy::ecs::system::SystemParam;
use bevy::math::Affine3A;
use bevy::prelude::*;
use bones_cubed_actor::asset::Actor;
#[cfg(feature = "render")]
use bones_cubed_actor::blockbench::BlockbenchModel;
use bones_cubed_actor::scene::ActorInstance;
use bones_cubed_block::asset::Block;
use bones_cubed_block::raycast::{CellRayHit, ray_box, ray_unit_cell};

use crate::chunk::BChunk;
use crate::fixed_actor::FixedActor;
use crate::logical_pos::LogicalPos;
use crate::pos::{BlockFace, BlockPos, ChunkPos, LocalPos};
use crate::world::BWorld;

/// How blocks are tested by a ray cast.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Reflect)]
#[type_path = "bones_cubed::world::raycast"]
pub enum RayCastMode {
    /// Every block that is not empty fills its whole cell. This is the
    /// cheapest mode and matches the logical voxel grid: a slab or a ramp
    /// counts as a full block.
    Grid,
    /// Blocks are tested against their real volume: shapes such as slabs,
    /// ramps and stairs use their exact solid, rotated by their state,
    /// custom models use their triangles, and composite cells test each of
    /// their parts. A ray can pass over a slab through the empty part of its
    /// cell.
    #[default]
    Shape,
}

/// Options for a ray cast. The defaults find the first block or visible fixed
/// actor within 64 blocks, using block and actor shapes.
#[derive(Debug, Clone, Copy, PartialEq, Reflect)]
#[type_path = "bones_cubed::world::raycast"]
pub struct RayCastSettings {
    /// How far along the ray to look, in blocks. Defaults to `64.0`. Casts
    /// walk every cell up to this distance, loaded or not, so keep it as
    /// short as the use allows. Distances above [`MAX_RAY_DISTANCE`] are
    /// capped to it.
    pub max_distance: f32,
    /// How blocks are tested. Defaults to [`RayCastMode::Shape`].
    pub mode: RayCastMode,
    /// Whether the cells occupied by [`FixedActor`]s stop the ray. When
    /// off, the ray tests the blocks in those cells instead, which are
    /// usually empty markers. Defaults to `true`.
    ///
    /// In [`RayCastMode::Grid`] a fixed actor fills every cell of its
    /// footprint. In [`RayCastMode::Shape`] it is the box around its model
    /// in its rest pose, placed by its transform and cut to the footprint;
    /// a ray through the empty part of a footprint cell passes on. When the
    /// model's bounds are not known (the model has not loaded, has no
    /// geometry, or the `render` feature is off), the whole footprint is
    /// used, as in grid mode.
    pub fixed_actors: bool,
    /// Whether dynamic actors (an [`ActorInstance`] with a [`LogicalPos`]
    /// but no [`FixedActor`]) stop the ray. Defaults to `false`.
    ///
    /// An actor belongs to a world when it is a child of the world or of one
    /// of its chunks. In [`RayCastMode::Grid`] it fills the cells from its
    /// logical position up to its [`Actor::size`]. In [`RayCastMode::Shape`]
    /// it is a box of that size standing at its visual position, the bottom
    /// centre of its transform, turned by its rotation.
    pub dynamic_actors: bool,
    /// Whether hidden actors stop the ray. Defaults to `false`: a fixed or
    /// dynamic actor that is hidden is passed through, and the ray tests the
    /// blocks in its cells instead.
    ///
    /// An actor is hidden when its [`Visibility`] is `Hidden`, or when it is
    /// `Inherited` and the nearest ancestor that is not `Inherited` is
    /// `Hidden`. This follows Bevy's rules for `InheritedVisibility`, but
    /// reads [`Visibility`] directly, so it is up to date within the frame
    /// and works in apps that do not run Bevy's visibility systems. Without
    /// the `render` feature there is no [`Visibility`] and every actor is
    /// treated as visible.
    ///
    /// [`Visibility`]: https://docs.rs/bevy/latest/bevy/prelude/enum.Visibility.html
    pub hidden_actors: bool,
    /// The most hits to return, nearest first. The cast stops as soon as it
    /// has this many. Defaults to `1`. A value of `0` is treated as `1`; use
    /// `usize::MAX` to collect everything within
    /// [`max_distance`](Self::max_distance).
    pub max_hits: usize,
}

impl Default for RayCastSettings {
    fn default() -> Self {
        Self {
            max_distance: 64.0,
            mode: RayCastMode::Shape,
            fixed_actors: true,
            dynamic_actors: false,
            hidden_actors: false,
            max_hits: 1,
        }
    }
}

impl RayCastSettings {
    /// Sets [`Self::max_distance`].
    #[must_use]
    pub fn with_max_distance(mut self, max_distance: f32) -> Self {
        self.max_distance = max_distance;
        self
    }

    /// Sets [`Self::mode`].
    #[must_use]
    pub fn with_mode(mut self, mode: RayCastMode) -> Self {
        self.mode = mode;
        self
    }

    /// Sets [`Self::fixed_actors`].
    #[must_use]
    pub fn with_fixed_actors(mut self, enabled: bool) -> Self {
        self.fixed_actors = enabled;
        self
    }

    /// Sets [`Self::dynamic_actors`].
    #[must_use]
    pub fn with_dynamic_actors(mut self, enabled: bool) -> Self {
        self.dynamic_actors = enabled;
        self
    }

    /// Sets [`Self::hidden_actors`].
    #[must_use]
    pub fn with_hidden_actors(mut self, enabled: bool) -> Self {
        self.hidden_actors = enabled;
        self
    }

    /// Sets [`Self::max_hits`].
    #[must_use]
    pub fn with_max_hits(mut self, max_hits: usize) -> Self {
        self.max_hits = max_hits;
        self
    }
}

/// The longest distance a [`BRayCast`] walks, in blocks, whatever
/// [`RayCastSettings::max_distance`] says.
pub const MAX_RAY_DISTANCE: f32 = 4096.0;

/// What a ray hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RayTarget {
    /// A block. In a composite cell, this is the part that was hit and its
    /// own state.
    Block {
        /// The block type.
        block: Handle<Block>,
        /// The block's state.
        state: u16,
    },
    /// A cell occupied by a fixed actor.
    FixedActor(Entity),
    /// A dynamic actor.
    DynamicActor(Entity),
}

/// One hit of a ray cast. Positions and directions are in the world's local
/// space.
#[derive(Debug, Clone, PartialEq)]
pub struct RayHit {
    /// The distance from the ray's origin, in blocks. `0.0` when the ray
    /// starts inside what it hit.
    pub distance: f32,
    /// Where the ray hit.
    pub point: Vec3,
    /// The unit surface normal at the hit, facing against the ray. On a
    /// ramp's slope this is tilted. For a ray that starts inside what it hit,
    /// it points against the ray's main axis.
    pub normal: Vec3,
    /// The cell that was hit.
    pub pos: BlockPos,
    /// The axis-aligned face nearest to [`Self::normal`]. In
    /// [`RayCastMode::Grid`], `pos.shift(face)` is the cell the ray came
    /// from, where a block can be placed.
    pub face: BlockFace,
    /// What was hit.
    pub target: RayTarget,
}

/// Why a ray cast could not run.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum RayCastError {
    /// The entity is not a [`BWorld`].
    #[error("entity {0:?} is not a world")]
    WorldNotFound(Entity),
    /// The entity is not a camera.
    #[error("entity {0:?} is not a camera")]
    CameraNotFound(Entity),
    /// The camera could not turn the viewport position into a ray.
    #[error("the camera could not cast a ray through the viewport position")]
    Viewport,
}

/// One cell crossed by a [`GridRay`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridStep {
    /// The cell.
    pub pos: BlockPos,
    /// The distance along the ray where it enters the cell, `0.0` for the
    /// starting cell.
    pub enter: f32,
    /// The distance along the ray where it leaves the cell.
    pub exit: f32,
    /// The face the ray entered through, or `None` for the starting cell.
    pub face: Option<BlockFace>,
}

/// Walks the cells a ray crosses, nearest first, up to a maximum distance.
///
/// This is the voxel traversal of Amanatides and Woo: every cell the ray
/// passes through is visited exactly once. Where the ray crosses an edge or
/// corner exactly, the cells that only touch it may be skipped.
#[derive(Debug, Clone)]
pub struct GridRay {
    pos: IVec3,
    step: IVec3,
    next: Vec3,
    delta: Vec3,
    enter: f32,
    face: Option<BlockFace>,
    max_distance: f32,
    done: bool,
}

impl GridRay {
    /// Walks the cells along `ray`, in the world's local space, up to
    /// `max_distance` blocks. With an infinite distance the walk never ends
    /// on its own.
    pub fn new(ray: Ray3d, max_distance: f32) -> Self {
        let origin = ray.origin;
        let direction = *ray.direction;
        let pos = origin.floor().as_ivec3();
        let step = direction.signum().as_ivec3();
        let mut next = Vec3::INFINITY;
        let mut delta = Vec3::INFINITY;
        for axis in 0 .. 3 {
            let d = direction[axis];
            if d == 0.0 {
                continue;
            }
            delta[axis] = (1.0 / d).abs();
            let boundary = if d > 0.0 {
                pos[axis] as f32 + 1.0
            } else {
                pos[axis] as f32
            };
            next[axis] = (boundary - origin[axis]) / d;
        }
        Self {
            pos,
            step: IVec3::new(
                if direction.x == 0.0 { 0 } else { step.x },
                if direction.y == 0.0 { 0 } else { step.y },
                if direction.z == 0.0 { 0 } else { step.z },
            ),
            next,
            delta,
            enter: 0.0,
            face: None,
            max_distance: max_distance.max(0.0),
            done: !origin.is_finite() || max_distance.is_nan(),
        }
    }
}

impl Iterator for GridRay {
    type Item = GridStep;

    fn next(&mut self) -> Option<GridStep> {
        if self.done || self.enter > self.max_distance {
            return None;
        }
        let axis = if self.next.x <= self.next.y && self.next.x <= self.next.z {
            0
        } else if self.next.y <= self.next.z {
            1
        } else {
            2
        };
        let exit = self.next[axis];
        let item = GridStep {
            pos: self.pos.into(),
            enter: self.enter,
            exit,
            face: self.face,
        };
        if !exit.is_finite() {
            self.done = true;
            return Some(item);
        }
        let Some(moved) = self.pos[axis].checked_add(self.step[axis]) else {
            self.done = true;
            return Some(item);
        };
        self.pos[axis] = moved;
        self.enter = exit;
        self.next[axis] += self.delta[axis];
        let mut entered = IVec3::ZERO;
        entered[axis] = -self.step[axis];
        self.face = Some(face_of(entered));
        Some(item)
    }
}

fn face_of(direction: IVec3) -> BlockFace {
    BlockFace::from_normal(direction.as_vec3())
}

type FixedActorData = (
    &'static ActorInstance,
    &'static LogicalPos,
    &'static FixedActor,
    &'static Transform,
);

type DynamicActorData = (
    Entity,
    &'static ActorInstance,
    &'static LogicalPos,
    &'static ChildOf,
    Option<&'static GlobalTransform>,
);

/// System parameter for casting rays against the blocks and actors of a
/// [`BWorld`].
///
/// Only loaded chunks are tested; the ray passes through unloaded space and
/// through blocks whose asset has not loaded.
#[derive(SystemParam)]
pub struct BRayCast<'w, 's> {
    blocks: Res<'w, Assets<Block>>,
    actors: Option<Res<'w, Assets<Actor>>>,
    worlds: Query<'w, 's, (&'static BWorld, Option<&'static GlobalTransform>)>,
    chunks: Query<'w, 's, &'static BChunk>,
    parents: Query<'w, 's, &'static ChildOf>,
    dynamic_actors: Query<'w, 's, DynamicActorData, Without<FixedActor>>,
    fixed_actors: Query<'w, 's, FixedActorData>,
    #[cfg(feature = "render")]
    models: Option<Res<'w, Assets<BlockbenchModel>>>,
    #[cfg(feature = "render")]
    visibility: Query<'w, 's, &'static Visibility>,
    #[cfg(feature = "render")]
    cameras: Query<'w, 's, (&'static Camera, &'static GlobalTransform)>,
}

impl BRayCast<'_, '_> {
    /// Casts a ray in the world's local space and returns its hits, nearest
    /// first.
    pub fn cast_ray(
        &self,
        world: Entity,
        ray: Ray3d,
        settings: &RayCastSettings,
    ) -> Result<Vec<RayHit>, RayCastError> {
        let (bworld, _) = self
            .worlds
            .get(world)
            .map_err(|_| RayCastError::WorldNotFound(world))?;
        let max_hits = settings.max_hits.max(1);
        let settings = &RayCastSettings {
            max_distance: settings.max_distance.min(MAX_RAY_DISTANCE),
            ..*settings
        };
        let mut hits = self.cast_blocks(bworld, ray, settings, max_hits);
        if settings.dynamic_actors {
            let limit = if hits.len() >= max_hits {
                hits.last()
                    .map_or(settings.max_distance, |hit| hit.distance)
            } else {
                settings.max_distance
            };
            hits.extend(self.cast_dynamic_actors(world, ray, settings, limit));
            hits.sort_by(|a, b| a.distance.total_cmp(&b.distance));
            hits.truncate(max_hits);
        }
        Ok(hits)
    }

    /// Casts a ray given in Bevy's global space, such as one from a camera,
    /// after moving it into the world's local space. The world's scale does
    /// not stretch the ray: distances are still in blocks.
    pub fn cast_global_ray(
        &self,
        world: Entity,
        ray: Ray3d,
        settings: &RayCastSettings,
    ) -> Result<Vec<RayHit>, RayCastError> {
        let ray = self.to_world_space(world, ray)?;
        self.cast_ray(world, ray, settings)
    }

    /// Moves a ray from Bevy's global space into the world's local space.
    pub fn to_world_space(&self, world: Entity, ray: Ray3d) -> Result<Ray3d, RayCastError> {
        let (_, transform) = self
            .worlds
            .get(world)
            .map_err(|_| RayCastError::WorldNotFound(world))?;
        let Some(transform) = transform else {
            return Ok(ray);
        };
        let inverse = transform.affine().inverse();
        let origin = inverse.transform_point3(ray.origin);
        let direction = inverse.transform_vector3(*ray.direction);
        Ok(Ray3d {
            origin,
            direction: Dir3::new(direction).unwrap_or(ray.direction),
        })
    }

    /// Casts a ray from a camera through a position in its viewport, in
    /// logical pixels from the top left, as for a cursor.
    #[cfg(feature = "render")]
    pub fn cast_from_camera(
        &self,
        world: Entity,
        camera: Entity,
        viewport_position: Vec2,
        settings: &RayCastSettings,
    ) -> Result<Vec<RayHit>, RayCastError> {
        let (camera_data, transform) = self
            .cameras
            .get(camera)
            .map_err(|_| RayCastError::CameraNotFound(camera))?;
        let ray = camera_data
            .viewport_to_world(transform, viewport_position)
            .map_err(|_| RayCastError::Viewport)?;
        self.cast_global_ray(world, ray, settings)
    }

    /// Casts a ray from a camera through the centre of its viewport, as for
    /// a crosshair.
    #[cfg(feature = "render")]
    pub fn cast_from_camera_center(
        &self,
        world: Entity,
        camera: Entity,
        settings: &RayCastSettings,
    ) -> Result<Vec<RayHit>, RayCastError> {
        let (camera_data, _) = self
            .cameras
            .get(camera)
            .map_err(|_| RayCastError::CameraNotFound(camera))?;
        let size = camera_data
            .logical_viewport_size()
            .ok_or(RayCastError::Viewport)?;
        self.cast_from_camera(world, camera, size / 2.0, settings)
    }

    fn cast_blocks(
        &self,
        world: &BWorld,
        ray: Ray3d,
        settings: &RayCastSettings,
        max_hits: usize,
    ) -> Vec<RayHit> {
        let mut hits = Vec::new();
        let direction = *ray.direction;
        let mut chunk: Option<(ChunkPos, Option<&BChunk>)> = None;
        for step in GridRay::new(ray, settings.max_distance) {
            let chunk_pos = step.pos.chunk_pos();
            let current = match chunk {
                Some((pos, current)) if pos == chunk_pos => current,
                _ => {
                    let current = world
                        .get_chunk(chunk_pos)
                        .and_then(|entity| self.chunks.get(entity).ok());
                    chunk = Some((chunk_pos, current));
                    current
                }
            };
            let Some(current) = current else {
                continue;
            };
            let local = step.pos.local_pos();
            let corner = step.pos.as_vec3();
            let cell_origin = ray.origin - corner;

            let actor = current
                .get_fixed_actor(local)
                .filter(|&actor| settings.fixed_actors && self.is_actor_shown(actor, settings));
            let hit = actor
                .and_then(|actor| {
                    self.fixed_actor_hit(actor, &step, ray, settings.mode)
                        .map(|hit| (hit, RayTarget::FixedActor(actor)))
                })
                .or_else(|| {
                    self.block_hit(current, local, &step, cell_origin, direction, settings.mode)
                });
            let Some((cell_hit, target)) = hit else {
                continue;
            };
            if cell_hit.distance > settings.max_distance {
                continue;
            }
            hits.push(RayHit {
                distance: cell_hit.distance,
                point: ray.get_point(cell_hit.distance),
                normal: cell_hit.normal,
                pos: step.pos,
                face: BlockFace::from_normal(cell_hit.normal),
                target,
            });
            if hits.len() >= max_hits {
                break;
            }
        }
        hits
    }

    /// Whether an actor can stop the ray under these settings, given its
    /// visibility.
    fn is_actor_shown(&self, actor: Entity, settings: &RayCastSettings) -> bool {
        settings.hidden_actors || !self.is_hidden(actor)
    }

    /// Whether an entity is hidden by its own [`Visibility`] or an
    /// ancestor's, by the same rules as Bevy's `InheritedVisibility`.
    #[cfg(feature = "render")]
    fn is_hidden(&self, mut entity: Entity) -> bool {
        // The hierarchy is short (actor, chunk, world); the bound only guards
        // against a malformed one.
        for _ in 0 .. 64 {
            match self.visibility.get(entity) {
                Ok(Visibility::Hidden) => return true,
                Ok(Visibility::Visible) => return false,
                Ok(Visibility::Inherited) | Err(_) => {}
            }
            let Ok(parent) = self.parents.get(entity) else {
                return false;
            };
            entity = parent.parent();
        }
        false
    }

    #[cfg(not(feature = "render"))]
    fn is_hidden(&self, _entity: Entity) -> bool {
        false
    }

    /// The hit on the part of a fixed actor inside one footprint cell.
    fn fixed_actor_hit(
        &self,
        actor: Entity,
        step: &GridStep,
        ray: Ray3d,
        mode: RayCastMode,
    ) -> Option<CellRayHit> {
        let direction = *ray.direction;
        let bounds = match mode {
            RayCastMode::Grid => None,
            RayCastMode::Shape => self.fixed_actor_bounds(actor),
        };
        let Some((min, max)) = bounds else {
            return grid_hit(step, direction);
        };
        let cell = step.pos.as_vec3();
        let (min, max) = (min.max(cell), max.min(cell + Vec3::ONE));
        if min.cmpgt(max).any() {
            return None;
        }
        ray_box(ray.origin, direction, min, max)
    }

    /// The box around a fixed actor's model in its rest pose, in the
    /// world's local space, or `None` if it is not known.
    #[cfg(feature = "render")]
    fn fixed_actor_bounds(&self, actor: Entity) -> Option<(Vec3, Vec3)> {
        let (instance, logical, fixed, transform) = self.fixed_actors.get(actor).ok()?;
        let model = self.actors.as_ref()?.get(&instance.0)?.model();
        let (min, max) = self.models.as_ref()?.get(model)?.rest_bounds()?;
        // The actor's transform is relative to its chunk, whose origin is the
        // anchor's world position less its position in the chunk.
        let chunk_origin = logical.as_vec3() - fixed.pos().as_vec3();
        let to_world = Affine3A::from_translation(chunk_origin)
            * transform.compute_affine()
            * Affine3A::from_quat(MODEL_ROOT_ROTATION);
        Some(transformed_box(to_world, min, max))
    }

    #[cfg(not(feature = "render"))]
    fn fixed_actor_bounds(&self, actor: Entity) -> Option<(Vec3, Vec3)> {
        let _ = (actor, &self.fixed_actors);
        None
    }

    fn block_hit(
        &self,
        chunk: &BChunk,
        local: LocalPos,
        step: &GridStep,
        cell_origin: Vec3,
        direction: Vec3,
        mode: RayCastMode,
    ) -> Option<(CellRayHit, RayTarget)> {
        let (handle, state) = chunk.get_block_with_state(local);
        let block = self.blocks.get(handle)?;
        let single;
        let parts = if block.is_composite() {
            chunk.composition(state)?
        } else {
            single = [(handle.clone(), state)];
            &single[..]
        };
        let target = |handle: &Handle<Block>, state| RayTarget::Block {
            block: handle.clone(),
            state,
        };
        match mode {
            RayCastMode::Grid => {
                let solid = |(handle, _): &&(Handle<Block>, u16)| {
                    self.blocks
                        .get(handle)
                        .is_some_and(|block| !block.model().is_empty())
                };
                let (handle, state) = parts.iter().find(solid)?;
                grid_hit(step, direction).map(|hit| (hit, target(handle, *state)))
            }
            RayCastMode::Shape => parts
                .iter()
                .filter_map(|(handle, state)| {
                    let hit = self.blocks.get(handle)?.ray_intersection(
                        *state,
                        cell_origin,
                        direction,
                    )?;
                    Some((hit, target(handle, *state)))
                })
                .min_by(|(a, _), (b, _)| a.distance.total_cmp(&b.distance)),
        }
    }

    fn cast_dynamic_actors(
        &self,
        world: Entity,
        ray: Ray3d,
        settings: &RayCastSettings,
        max_distance: f32,
    ) -> Vec<RayHit> {
        let world_transform = self
            .worlds
            .get(world)
            .ok()
            .and_then(|(_, transform)| transform.copied());
        let mut hits = Vec::new();
        for (entity, instance, logical, parent, transform) in &self.dynamic_actors {
            let parent = parent.parent();
            let in_world = parent == world
                || (self.chunks.contains(parent)
                    && self
                        .parents
                        .get(parent)
                        .is_ok_and(|chunk_parent| chunk_parent.parent() == world));
            if !in_world || !self.is_actor_shown(entity, settings) {
                continue;
            }
            let size = self
                .actors
                .as_ref()
                .and_then(|actors| actors.get(&instance.0))
                .map(Actor::size)
                .filter(|size| size.min_element() > 0)
                .unwrap_or(UVec3::ONE)
                .as_vec3();
            let (min, max) = match settings.mode {
                RayCastMode::Grid => {
                    let min = logical.as_vec3();
                    (min, min + size)
                }
                RayCastMode::Shape => {
                    let Some(transform) = transform else {
                        continue;
                    };
                    let local = match world_transform {
                        Some(world) => world.affine().inverse() * transform.affine(),
                        None => transform.affine(),
                    };
                    // A box of `size` standing on the transform's origin.
                    let half = size * Vec3::new(0.5, 0.0, 0.5);
                    transformed_box(
                        local,
                        Vec3::new(-half.x, 0.0, -half.z),
                        Vec3::new(half.x, size.y, half.z),
                    )
                }
            };
            let Some(hit) = ray_box(ray.origin, *ray.direction, min, max) else {
                continue;
            };
            if hit.distance > max_distance {
                continue;
            }
            let point = ray.get_point(hit.distance);
            // The cell just inside the surface that was hit.
            let inside = (point - hit.normal * 1e-4)
                .clamp(min, (max - Vec3::splat(1e-4)).max(min))
                .floor()
                .as_ivec3();
            hits.push(RayHit {
                distance: hit.distance,
                point,
                normal: hit.normal,
                pos: inside.into(),
                face: BlockFace::from_normal(hit.normal),
                target: RayTarget::DynamicActor(entity),
            });
        }
        hits
    }
}

/// The rotation of an actor's model under its entity, as set by the actor
/// renderer in `bones_cubed::actor`.
#[cfg(feature = "render")]
const MODEL_ROOT_ROTATION: Quat = Quat::from_xyzw(0.0, 1.0, 0.0, 0.0);

/// The axis-aligned box around the box from `min` to `max` after a
/// transform.
fn transformed_box(transform: Affine3A, min: Vec3, max: Vec3) -> (Vec3, Vec3) {
    let mut out_min = Vec3::INFINITY;
    let mut out_max = Vec3::NEG_INFINITY;
    for corner in 0 .. 8 {
        let point = Vec3::new(
            if corner & 1 == 0 { min.x } else { max.x },
            if corner & 2 == 0 { min.y } else { max.y },
            if corner & 4 == 0 { min.z } else { max.z },
        );
        let point = transform.transform_point3(point);
        out_min = out_min.min(point);
        out_max = out_max.max(point);
    }
    (out_min, out_max)
}

/// The hit on a whole cell for a grid step.
fn grid_hit(step: &GridStep, direction: Vec3) -> Option<CellRayHit> {
    let normal = match step.face {
        Some(face) => face.normal(),
        // The ray starts in this cell; reuse the cell test's inside normal.
        None => {
            return ray_unit_cell(Vec3::splat(0.5), direction);
        }
    };
    Some(CellRayHit {
        distance: step.enter,
        normal,
    })
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;
    use bones_cubed_block::models::BlockModel;
    use bones_cubed_block::rotation::BlockRotation;
    use bones_cubed_block::shape::{ShapeKind, ShapeProperties, Slab};

    use super::*;
    use crate::fixed_actor::{FixedActorTypes, sync_fixed_actors};
    use crate::param::BChunkWriter;

    fn ray(origin: Vec3, direction: Vec3) -> Ray3d {
        Ray3d::new(origin, Dir3::new(direction).unwrap())
    }

    #[test]
    fn grid_ray_visits_every_crossed_cell_in_order() {
        let cells: Vec<_> = GridRay::new(ray(Vec3::new(0.5, 0.5, 0.5), Vec3::X), 3.0)
            .map(|step| (step.pos, step.enter, step.face))
            .collect();
        assert_eq!(
            cells,
            vec![
                (BlockPos::new(0, 0, 0), 0.0, None),
                (BlockPos::new(1, 0, 0), 0.5, Some(BlockFace::West)),
                (BlockPos::new(2, 0, 0), 1.5, Some(BlockFace::West)),
                (BlockPos::new(3, 0, 0), 2.5, Some(BlockFace::West)),
            ]
        );

        let diagonal: Vec<_> = GridRay::new(
            ray(Vec3::new(0.2, 0.5, 0.7), Vec3::new(-1.0, 0.0, -1.0)),
            1.0,
        )
        .map(|step| step.pos)
        .collect();
        assert_eq!(
            diagonal,
            vec![
                BlockPos::new(0, 0, 0),
                BlockPos::new(-1, 0, 0),
                BlockPos::new(-1, 0, -1),
            ]
        );
    }

    #[test]
    fn grid_ray_handles_negative_coordinates() {
        let cells: Vec<_> = GridRay::new(ray(Vec3::new(-0.5, -0.5, -0.5), Vec3::NEG_Y), 1.0)
            .map(|step| (step.pos, step.face))
            .collect();
        assert_eq!(
            cells,
            vec![
                (BlockPos::new(-1, -1, -1), None),
                (BlockPos::new(-1, -2, -1), Some(BlockFace::Top)),
            ]
        );
    }

    fn cube_model() -> BlockModel {
        #[cfg(feature = "render")]
        {
            use bones_cubed_block::models::cube::CubeProperties;
            use bones_cubed_block::models::face::{FaceProperties, TextureRotation};
            let face = FaceProperties {
                texture_layer: 0,
                rotation: TextureRotation::identity(),
            };
            BlockModel::Cube(CubeProperties {
                tileset: Handle::default(),
                top_face: face,
                bottom_face: face,
                north_face: face,
                south_face: face,
                east_face: face,
                west_face: face,
            })
        }
        #[cfg(not(feature = "render"))]
        BlockModel::Cube()
    }

    fn slab_model() -> BlockModel {
        #[cfg(feature = "render")]
        {
            let BlockModel::Cube(cube) = cube_model() else {
                unreachable!()
            };
            BlockModel::Shape(ShapeKind::Slab, cube)
        }
        #[cfg(not(feature = "render"))]
        BlockModel::Shape(ShapeKind::Slab)
    }

    struct Scene {
        app: App,
        world: Entity,
        chunk: Entity,
        air: Handle<Block>,
        stone: Handle<Block>,
        slab: Handle<Block>,
        door: Handle<Block>,
        hall: Handle<Block>,
        rock: Handle<Block>,
    }

    fn scene() -> Scene {
        let mut app = App::new();
        let mut types = FixedActorTypes::default();
        let mut blocks = Assets::<Block>::default();
        let air = blocks.add(Block::new("Air", BlockModel::Empty));
        let stone = blocks.add(Block::new("Stone", cube_model()));
        let slab = blocks.add(Block::new("Slab", slab_model()).with_rotation(BlockRotation::Full));
        let door =
            types.register_sized(&mut blocks, Handle::default(), "Door", UVec3::new(1, 2, 1));
        let hall = types.register_sized(
            &mut blocks,
            bevy::asset::uuid_handle!("6a1f3a52-0d1f-4f5b-9c55-0b5d2f6f1c11"),
            "Hall",
            UVec3::new(5, 3, 5),
        );
        let rock = types.register(
            &mut blocks,
            bevy::asset::uuid_handle!("2c0f8e4e-5d6b-4a43-8f0e-7d1e9b3a6c22"),
            "Rock",
        );
        app.add_plugins(MinimalPlugins)
            .insert_resource(types)
            .insert_resource(blocks)
            .add_observer(crate::world::chunk_spawned)
            .add_systems(Update, sync_fixed_actors);
        let world = app.world_mut().spawn(BWorld::default()).id();
        let chunk = app
            .world_mut()
            .spawn((
                ChildOf(world),
                BChunk::new(ChunkPos::new(0, 0, 0), air.clone()),
            ))
            .id();
        Scene {
            app,
            world,
            chunk,
            air,
            stone,
            slab,
            door,
            hall,
            rock,
        }
    }

    impl Scene {
        fn set(&mut self, pos: BlockPos, block: &Handle<Block>, state: u16) {
            let (chunk, block) = (self.chunk, block.clone());
            self.app
                .world_mut()
                .run_system_once(move |mut writer: BChunkWriter| {
                    writer.chunk_mut(chunk).unwrap().set_block_with_state(
                        pos.local_pos(),
                        &block,
                        state,
                    );
                })
                .unwrap();
        }

        /// Places a fixed actor and returns its entity.
        fn place_actor(&mut self, anchor: BlockPos, marker: &Handle<Block>) -> Entity {
            let (chunk, marker, air) = (self.chunk, marker.clone(), self.air.clone());
            self.app
                .world_mut()
                .run_system_once(move |mut writer: BChunkWriter| {
                    assert!(writer.chunk_mut(chunk).unwrap().try_place_block(
                        anchor.local_pos(),
                        &marker,
                        &air
                    ));
                })
                .unwrap();
            self.app.update();
            self.app
                .world()
                .get::<BChunk>(chunk)
                .unwrap()
                .get_fixed_actor(anchor.local_pos())
                .unwrap()
        }

        fn cast(&mut self, ray: Ray3d, settings: RayCastSettings) -> Vec<RayHit> {
            let world = self.world;
            self.app
                .world_mut()
                .run_system_once(move |raycast: BRayCast| {
                    raycast.cast_ray(world, ray, &settings).unwrap()
                })
                .unwrap()
        }
    }

    #[test]
    fn grid_mode_treats_shapes_as_full_cells_and_shape_mode_does_not() {
        let mut scene = scene();
        let half = ShapeProperties::Slab(Slab {
            height: 3,
            centered: false,
        })
        .apply(0);
        let slab = scene.slab.clone();
        let stone = scene.stone.clone();
        scene.set(BlockPos::new(3, 4, 2), &slab, half);
        scene.set(BlockPos::new(6, 4, 2), &stone, 0);

        // A ray at three quarters of the slab's cell height.
        let over = ray(Vec3::new(0.0, 4.75, 2.5), Vec3::X);
        let grid = scene.cast(
            over,
            RayCastSettings::default().with_mode(RayCastMode::Grid),
        );
        assert_eq!(grid.len(), 1);
        assert_eq!(grid[0].pos, BlockPos::new(3, 4, 2));
        assert_eq!(grid[0].face, BlockFace::West);
        assert_eq!(grid[0].distance, 3.0);
        assert_eq!(
            grid[0].target,
            RayTarget::Block {
                block: slab.clone(),
                state: half
            }
        );

        let shape = scene.cast(over, RayCastSettings::default());
        assert_eq!(shape[0].pos, BlockPos::new(6, 4, 2));
        assert_eq!(shape[0].distance, 6.0);

        // From above, the slab is hit on its top, half way down the cell.
        let down = scene.cast(
            ray(Vec3::new(3.5, 10.0, 2.5), Vec3::NEG_Y),
            RayCastSettings::default(),
        );
        assert_eq!(down[0].pos, BlockPos::new(3, 4, 2));
        assert_eq!(down[0].face, BlockFace::Top);
        assert!((down[0].point.y - 4.5).abs() < 1e-4);
    }

    #[test]
    fn max_distance_and_max_hits_limit_the_cast() {
        let mut scene = scene();
        let stone = scene.stone.clone();
        for x in [2, 4, 6, 8] {
            scene.set(BlockPos::new(x, 1, 1), &stone, 0);
        }
        let along = ray(Vec3::new(0.5, 1.5, 1.5), Vec3::X);
        let all = scene.cast(along, RayCastSettings::default().with_max_hits(usize::MAX));
        let positions: Vec<_> = all.iter().map(|hit| hit.pos.x).collect();
        assert_eq!(positions, vec![2, 4, 6, 8]);

        let two = scene.cast(along, RayCastSettings::default().with_max_hits(2));
        assert_eq!(two.len(), 2);

        let near = scene.cast(
            along,
            RayCastSettings::default()
                .with_max_hits(usize::MAX)
                .with_max_distance(4.0),
        );
        let positions: Vec<_> = near.iter().map(|hit| hit.pos.x).collect();
        assert_eq!(positions, vec![2, 4]);

        // Unloaded chunks are passed through.
        let away = scene.cast(
            ray(Vec3::new(-20.5, 1.5, 1.5), Vec3::X),
            RayCastSettings::default(),
        );
        assert_eq!(away[0].pos, BlockPos::new(2, 1, 1));
    }

    #[test]
    fn fixed_actors_stop_the_ray_unless_disabled() {
        let mut scene = scene();
        let (chunk, door, air) = (scene.chunk, scene.door.clone(), scene.air.clone());
        let anchor = BlockPos::new(5, 2, 5);
        scene
            .app
            .world_mut()
            .run_system_once(move |mut writer: BChunkWriter| {
                assert!(writer.chunk_mut(chunk).unwrap().try_place_block(
                    anchor.local_pos(),
                    &door,
                    &air
                ));
            })
            .unwrap();
        scene.app.update();
        let actor = scene
            .app
            .world()
            .get::<BChunk>(chunk)
            .unwrap()
            .get_fixed_actor(anchor.local_pos())
            .unwrap();
        let stone = scene.stone.clone();
        scene.set(BlockPos::new(5, 3, 2), &stone, 0);

        // The ray crosses the door's upper cell, then reaches the stone.
        let toward = ray(Vec3::new(5.5, 3.5, 9.5), Vec3::NEG_Z);
        let hits = scene.cast(toward, RayCastSettings::default());
        assert_eq!(hits[0].target, RayTarget::FixedActor(actor));
        assert_eq!(hits[0].pos, BlockPos::new(5, 3, 5));
        assert_eq!(hits[0].face, BlockFace::North);

        let through = scene.cast(toward, RayCastSettings::default().with_fixed_actors(false));
        assert_eq!(through[0].pos, BlockPos::new(5, 3, 2));
    }

    #[test]
    fn dynamic_actors_are_opt_in() {
        let mut scene = scene();
        let (world, chunk) = (scene.world, scene.chunk);
        let stone = scene.stone.clone();
        scene.set(BlockPos::new(1, 0, 8), &stone, 0);
        let free = scene.app.world_mut().spawn((
            ActorInstance(Handle::default()),
            LogicalPos::new(1, 0, 3),
            Transform::from_xyz(1.5, 0.0, 3.5),
            GlobalTransform::from_xyz(1.5, 0.0, 3.5),
        ));
        let _ = free;
        let actor = scene
            .app
            .world_mut()
            .spawn((
                ChildOf(chunk),
                ActorInstance(Handle::default()),
                LogicalPos::new(1, 0, 5),
                GlobalTransform::from_xyz(1.5, 0.0, 5.5),
            ))
            .id();
        let _ = world;

        let toward = ray(Vec3::new(1.5, 0.5, 0.5), Vec3::Z);
        assert_eq!(
            scene.cast(toward, RayCastSettings::default())[0].pos,
            BlockPos::new(1, 0, 8)
        );
        for mode in [RayCastMode::Grid, RayCastMode::Shape] {
            let hits = scene.cast(
                toward,
                RayCastSettings::default()
                    .with_mode(mode)
                    .with_dynamic_actors(true)
                    .with_max_hits(usize::MAX),
            );
            // The actor without a world is ignored.
            assert_eq!(hits.len(), 2, "{mode:?}");
            assert_eq!(hits[0].target, RayTarget::DynamicActor(actor));
            assert_eq!(hits[0].pos, BlockPos::new(1, 0, 5));
            assert_eq!(hits[0].face, BlockFace::South);
            assert!((hits[0].distance - 4.5).abs() < 1e-4, "{mode:?}");
            assert_eq!(hits[1].pos, BlockPos::new(1, 0, 8));
        }
    }

    #[test]
    fn rays_starting_inside_a_block_hit_it_at_zero() {
        let mut scene = scene();
        let stone = scene.stone.clone();
        scene.set(BlockPos::new(2, 2, 2), &stone, 0);
        for mode in [RayCastMode::Grid, RayCastMode::Shape] {
            let hits = scene.cast(
                ray(Vec3::new(2.5, 2.5, 2.5), Vec3::Y),
                RayCastSettings::default().with_mode(mode),
            );
            assert_eq!(hits[0].distance, 0.0);
            assert_eq!(hits[0].face, BlockFace::Bottom);
        }
    }

    #[cfg(feature = "render")]
    #[test]
    fn hidden_fixed_actors_are_passed_through() {
        let mut scene = scene();
        let door = scene.door.clone();
        let stone = scene.stone.clone();
        let actor = scene.place_actor(BlockPos::new(5, 2, 5), &door);
        scene.set(BlockPos::new(5, 3, 2), &stone, 0);
        let toward = ray(Vec3::new(5.5, 3.5, 9.5), Vec3::NEG_Z);

        // A visible actor still stops the ray.
        scene
            .app
            .world_mut()
            .entity_mut(actor)
            .insert(Visibility::Visible);
        let hits = scene.cast(toward, RayCastSettings::default());
        assert_eq!(hits[0].target, RayTarget::FixedActor(actor));

        // A hidden one is passed through, unless hidden actors are wanted.
        scene
            .app
            .world_mut()
            .entity_mut(actor)
            .insert(Visibility::Hidden);
        for mode in [RayCastMode::Grid, RayCastMode::Shape] {
            let settings = RayCastSettings::default().with_mode(mode);
            let hits = scene.cast(toward, settings);
            assert_eq!(hits.len(), 1, "{mode:?}");
            assert_eq!(hits[0].pos, BlockPos::new(5, 3, 2), "{mode:?}");
            assert!(matches!(hits[0].target, RayTarget::Block { .. }));
            let hits = scene.cast(toward, settings.with_hidden_actors(true));
            assert_eq!(hits[0].target, RayTarget::FixedActor(actor), "{mode:?}");
        }
    }

    #[cfg(feature = "render")]
    #[test]
    fn hidden_fixed_actors_reveal_the_blocks_below_and_behind() {
        // The reported case: a hidden actor's cell covers, on screen, the
        // top of a visible tile in front of and below it.
        let mut scene = scene();
        let rock = scene.rock.clone();
        let stone = scene.stone.clone();
        let actor = scene.place_actor(BlockPos::new(2, 3, 7), &rock);
        scene.set(BlockPos::new(2, 2, 6), &stone, 0);
        scene
            .app
            .world_mut()
            .entity_mut(actor)
            .insert(Visibility::Hidden);

        // From +X+Z above, aimed at the tile's top face through the actor.
        let target = Vec3::new(2.5, 3.0, 6.9);
        let origin = Vec3::new(2.5, 4.5, 8.4);
        let toward = ray(origin, target - origin);
        let settings = RayCastSettings::default();
        let hits = scene.cast(toward, settings.with_hidden_actors(true));
        assert_eq!(hits[0].target, RayTarget::FixedActor(actor));
        let hits = scene.cast(toward, settings);
        assert_eq!(hits[0].pos, BlockPos::new(2, 2, 6));
        assert_eq!(hits[0].face, BlockFace::Top);
        assert!(matches!(hits[0].target, RayTarget::Block { .. }));
    }

    #[cfg(feature = "render")]
    #[test]
    fn hidden_multi_cell_actors_are_passed_through_in_one_hit() {
        let mut scene = scene();
        let hall = scene.hall.clone();
        let stone = scene.stone.clone();
        let actor = scene.place_actor(BlockPos::new(4, 1, 4), &hall);
        scene.set(BlockPos::new(6, 2, 1), &stone, 0);
        scene.set(BlockPos::new(6, 0, 6), &stone, 0);

        // Along the hall's whole depth, then into the stone behind it.
        let along = ray(Vec3::new(6.5, 2.5, 12.5), Vec3::NEG_Z);
        // Diagonally down through every layer, to the stone under it.
        let down = ray(Vec3::new(4.2, 4.5, 4.2), Vec3::new(2.3, -4.0, 2.3));

        assert_eq!(
            scene.cast(along, RayCastSettings::default())[0].target,
            RayTarget::FixedActor(actor)
        );
        scene
            .app
            .world_mut()
            .entity_mut(actor)
            .insert(Visibility::Hidden);
        for mode in [RayCastMode::Grid, RayCastMode::Shape] {
            let settings = RayCastSettings::default().with_mode(mode).with_max_hits(1);
            let hits = scene.cast(along, settings);
            assert_eq!(hits.len(), 1, "{mode:?}");
            assert_eq!(hits[0].pos, BlockPos::new(6, 2, 1), "{mode:?}");
            let hits = scene.cast(down, settings);
            assert_eq!(hits.len(), 1, "{mode:?}");
            assert_eq!(hits[0].pos, BlockPos::new(6, 0, 6), "{mode:?}");
        }
    }

    #[cfg(feature = "render")]
    #[test]
    fn actors_inherit_hidden_visibility_from_their_ancestors() {
        let mut scene = scene();
        let (chunk, door, stone) = (scene.chunk, scene.door.clone(), scene.stone.clone());
        let actor = scene.place_actor(BlockPos::new(5, 2, 5), &door);
        scene.set(BlockPos::new(5, 3, 2), &stone, 0);
        let toward = ray(Vec3::new(5.5, 3.5, 9.5), Vec3::NEG_Z);
        let first = |scene: &mut Scene| scene.cast(toward, RayCastSettings::default())[0].pos;

        // No visibility anywhere: visible.
        assert_eq!(first(&mut scene), BlockPos::new(5, 3, 5));
        // Inherited from a hidden chunk: hidden.
        scene
            .app
            .world_mut()
            .entity_mut(chunk)
            .insert(Visibility::Hidden);
        scene
            .app
            .world_mut()
            .entity_mut(actor)
            .insert(Visibility::Inherited);
        assert_eq!(first(&mut scene), BlockPos::new(5, 3, 2));
        // Visible overrides a hidden parent.
        scene
            .app
            .world_mut()
            .entity_mut(actor)
            .insert(Visibility::Visible);
        assert_eq!(first(&mut scene), BlockPos::new(5, 3, 5));
    }

    #[cfg(feature = "render")]
    #[test]
    fn hidden_dynamic_actors_are_passed_through() {
        let mut scene = scene();
        let (chunk, stone) = (scene.chunk, scene.stone.clone());
        scene.set(BlockPos::new(1, 0, 8), &stone, 0);
        let actor = scene
            .app
            .world_mut()
            .spawn((
                ChildOf(chunk),
                ActorInstance(Handle::default()),
                LogicalPos::new(1, 0, 5),
                GlobalTransform::from_xyz(1.5, 0.0, 5.5),
                Visibility::Hidden,
            ))
            .id();
        let toward = ray(Vec3::new(1.5, 0.5, 0.5), Vec3::Z);
        for mode in [RayCastMode::Grid, RayCastMode::Shape] {
            let settings = RayCastSettings::default()
                .with_mode(mode)
                .with_dynamic_actors(true);
            assert_eq!(scene.cast(toward, settings)[0].pos, BlockPos::new(1, 0, 8));
            assert_eq!(
                scene.cast(toward, settings.with_hidden_actors(true))[0].target,
                RayTarget::DynamicActor(actor)
            );
        }
    }

    #[test]
    fn transformed_boxes_contain_every_corner() {
        let turn = Affine3A::from_translation(Vec3::new(2.0, 0.0, 3.0))
            * Affine3A::from_quat(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2));
        let (min, max) =
            transformed_box(turn, Vec3::new(-0.5, 0.0, -0.25), Vec3::new(0.5, 1.0, 0.25));
        assert!(min.abs_diff_eq(Vec3::new(1.75, 0.0, 2.5), 1e-5), "{min}");
        assert!(max.abs_diff_eq(Vec3::new(2.25, 1.0, 3.5), 1e-5), "{max}");
    }
}
