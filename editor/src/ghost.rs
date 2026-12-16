//! Non-interactive translucent geometry for previews.

use bevy::ecs::system::SystemParam;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use bones_cubed::actor::asset::Actor;
use bones_cubed::actor::blockbench::BlockbenchModel;
use bones_cubed::block::asset::Block;
use bones_cubed::tileset::material::{DefaultTilesetMaterial, Tileset, UseTileset};
use bones_cubed::world::chunk::Composition;
use bones_cubed::world::fixed_actor::{FixedActorRotation, FixedActorTypes};
use bones_cubed::world::pos::BlockPos;

use crate::block_icons::{actor_mesh, block_mesh};
use crate::clipboard::Clipboard;

const OPACITY: f32 = 0.46;
/// The tint of a block shown inside another one, through its walls.
const XRAY_COLOR: Color = Color::srgba(1.0, 1.0, 1.0, 0.32);
/// Large enough to draw the tint in front of the block around it. A
/// constant bias, in the depth buffer's smallest steps.
const XRAY_DEPTH_BIAS: f32 = 1.0e7;

/// The geometry of one placement, in block coordinates.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum GhostModel {
    Block(Handle<Block>, u16),
    /// Blocks added to a cell that already holds one. A tint shows them
    /// through the blocks around them.
    Inside(Composition),
    Composite(Composition),
    Actor(Handle<Block>, FixedActorRotation),
}

#[derive(Component)]
pub(crate) struct GhostTarget {
    pub world: Entity,
    pub pos: BlockPos,
    pub model: GhostModel,
}

#[derive(Default)]
pub(crate) struct ActiveGhost {
    entity: Option<Entity>,
    model: Option<GhostModel>,
}

#[derive(SystemParam)]
pub(crate) struct GhostMeshes<'w> {
    blocks: Res<'w, Assets<Block>>,
    actors: Res<'w, Assets<Actor>>,
    models: Res<'w, Assets<BlockbenchModel>>,
    fixed: Res<'w, FixedActorTypes>,
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<StandardMaterial>>,
    tilesets: ResMut<'w, Assets<Tileset>>,
    tileset_materials: ResMut<'w, Assets<DefaultTilesetMaterial>>,
}

impl GhostMeshes<'_> {
    /// Builds child meshes under a preview root in local block coordinates.
    pub fn spawn(&mut self, commands: &mut Commands, root: Entity, model: &GhostModel) -> bool {
        match model {
            GhostModel::Block(block, state) => self.block(commands, root, block, *state),
            GhostModel::Inside(parts) => {
                let mut visible = false;
                for (block, state) in parts {
                    self.xray(commands, root, block, *state);
                    visible |= self.block(commands, root, block, *state);
                }
                visible
            }
            GhostModel::Composite(parts) => {
                let mut visible = false;
                for (block, state) in parts {
                    visible |= self.block(commands, root, block, *state);
                }
                visible
            }
            GhostModel::Actor(block, rotation) => {
                let Some((mesh, atlas, size)) = self
                    .fixed
                    .actor(block)
                    .and_then(|actor| self.actors.get(actor))
                    .and_then(|actor| self.models.get(actor.model()))
                    .and_then(|model| {
                        let (mesh, atlas) = actor_mesh(model, &self.meshes)?;
                        Some((mesh, atlas, self.fixed.size(block)?))
                    })
                else {
                    return false;
                };
                let material = self.materials.add(StandardMaterial {
                    base_color: Color::WHITE.with_alpha(OPACITY),
                    base_color_texture: Some(atlas),
                    alpha_mode: AlphaMode::Blend,
                    unlit: true,
                    ..default()
                });
                commands.spawn((
                    Self::part(root, self.meshes.add(mesh), actor_pose(size, *rotation)),
                    MeshMaterial3d(material),
                ));
                true
            }
        }
    }

    fn part(root: Entity, mesh: Handle<Mesh>, transform: Transform) -> impl Bundle {
        (
            ChildOf(root),
            Mesh3d(mesh),
            transform,
            Pickable::IGNORE,
            NotShadowCaster,
            NotShadowReceiver,
        )
    }

    /// A flat tint of the block's shape, drawn over what is in front of it.
    fn xray(&mut self, commands: &mut Commands, root: Entity, block: &Handle<Block>, state: u16) {
        let Some((mesh, _)) = self
            .blocks
            .get(block)
            .and_then(|asset| block_mesh(asset, state))
        else {
            return;
        };
        let material = self.materials.add(StandardMaterial {
            base_color: XRAY_COLOR,
            alpha_mode: AlphaMode::Blend,
            unlit: true,
            depth_bias: XRAY_DEPTH_BIAS,
            ..default()
        });
        commands.spawn((
            Self::part(root, self.meshes.add(mesh), Transform::IDENTITY),
            MeshMaterial3d(material),
        ));
    }

    fn block(
        &mut self,
        commands: &mut Commands,
        root: Entity,
        block: &Handle<Block>,
        state: u16,
    ) -> bool {
        let Some((mut mesh, tileset)) = self
            .blocks
            .get(block)
            .and_then(|asset| block_mesh(asset, state))
        else {
            return false;
        };
        let Some(tileset) = self.tilesets.get(&tileset) else {
            return false;
        };
        let Some(material) = tileset.default_material() else {
            // Registered custom materials may have no default texture material.
            // In that case the solid-color mesh still shows the exact geometry.
            let material = self.materials.add(StandardMaterial {
                base_color: Color::WHITE.with_alpha(OPACITY),
                alpha_mode: AlphaMode::Blend,
                unlit: true,
                ..default()
            });
            commands.spawn((
                Self::part(root, self.meshes.add(mesh), Transform::IDENTITY),
                MeshMaterial3d(material),
            ));
            return true;
        };
        let Some(tileset) = blended_tileset(tileset, &material, &mut self.tileset_materials) else {
            return false;
        };
        fade_vertices(&mut mesh);
        let tileset = self.tilesets.add(tileset);
        commands.spawn((
            Self::part(root, self.meshes.add(mesh), Transform::IDENTITY),
            UseTileset(tileset),
        ));
        true
    }
}

fn fade_vertices(mesh: &mut Mesh) {
    if let Some(VertexAttributeValues::Float32x4(colors)) =
        mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR)
    {
        for color in colors {
            color[3] *= OPACITY;
        }
    }
}

fn blended_tileset(
    tileset: &Tileset,
    material: &Handle<DefaultTilesetMaterial>,
    materials: &mut Assets<DefaultTilesetMaterial>,
) -> Option<Tileset> {
    let material = materials
        .get(material)?
        .clone()
        .with_alpha_mode(AlphaMode::Blend);
    let material = materials.add(material);
    Some(
        Tileset::new(tileset.name().to_owned(), vec![], material).with_alpha_mode(AlphaMode::Blend),
    )
}

/// A temporary clipboard world. Its mesh batching, composition trimming,
/// and actor geometry come from the regular world renderer.
#[derive(Component)]
pub(crate) struct GhostWorld;

#[derive(Component)]
pub(crate) struct GhostSurface(Option<AssetId<Mesh>>);

pub(crate) fn show_worlds(
    mut commands: Commands,
    worlds: Query<(), With<GhostWorld>>,
    parents: Query<&ChildOf>,
    surfaces: Query<
        (
            Entity,
            Ref<Mesh3d>,
            Option<&UseTileset>,
            Option<&MeshMaterial3d<StandardMaterial>>,
            Option<&MeshMaterial3d<DefaultTilesetMaterial>>,
            Option<&GhostSurface>,
        ),
        Or<(
            Changed<Mesh3d>,
            Changed<MeshMaterial3d<StandardMaterial>>,
            Changed<MeshMaterial3d<DefaultTilesetMaterial>>,
        )>,
    >,
    (mut meshes, mut tilesets, mut tileset_materials, mut standard_materials): (
        ResMut<Assets<Mesh>>,
        ResMut<Assets<Tileset>>,
        ResMut<Assets<DefaultTilesetMaterial>>,
        ResMut<Assets<StandardMaterial>>,
    ),
) {
    if worlds.is_empty() {
        return;
    }
    for (entity, mesh, tileset, standard, actor, surface) in &surfaces {
        if !parents.iter_ancestors(entity).any(|id| worlds.contains(id)) {
            continue;
        }
        let mut ghost_mesh = None;
        if let Some(UseTileset(tileset)) = tileset {
            // Remeshing swaps the chunk's private mesh asset while retaining
            // the mesh entity and its translucent tileset.
            if !mesh.is_changed() || surface.is_some_and(|surface| surface.0 == Some(mesh.0.id())) {
                continue;
            }
            let Some(mut faded) = meshes.get(&mesh.0).cloned() else {
                continue;
            };
            if surface.is_none() {
                let Some(tileset) = tilesets.get(tileset) else {
                    continue;
                };
                let Some(material) = tileset.default_material() else {
                    let flat = standard_materials.add(StandardMaterial {
                        base_color: Color::WHITE.with_alpha(OPACITY),
                        alpha_mode: AlphaMode::Blend,
                        unlit: true,
                        ..default()
                    });
                    commands
                        .entity(entity)
                        .remove::<UseTileset>()
                        .insert(MeshMaterial3d(flat));
                    commands.entity(entity).insert((
                        GhostSurface(None),
                        NotShadowCaster,
                        NotShadowReceiver,
                        Pickable::IGNORE,
                    ));
                    continue;
                };
                let Some(blended) = blended_tileset(tileset, &material, &mut tileset_materials)
                else {
                    continue;
                };
                commands
                    .entity(entity)
                    .insert(UseTileset(tilesets.add(blended)));
            }
            fade_vertices(&mut faded);
            // Give the renderer a fresh asset for the transparent geometry.
            let mesh = meshes.add(faded);
            ghost_mesh = Some(mesh.id());
            commands.entity(entity).insert(Mesh3d(mesh));
        } else if let Some(material) = actor {
            // Actors use the default tileset material without a tileset.
            // Their meshes have no vertex colours, so the faded copy gets
            // its own.
            if surface.is_some_and(|surface| surface.0 == Some(mesh.0.id())) {
                continue;
            }
            let Some(material) = tileset_materials.get(&material.0).cloned() else {
                continue;
            };
            let Some(mut faded) = meshes.get(&mesh.0).cloned() else {
                continue;
            };
            let colors = vec![[1.0, 1.0, 1.0, OPACITY]; faded.count_vertices()];
            faded.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
            let mesh = meshes.add(faded);
            ghost_mesh = Some(mesh.id());
            let material = tileset_materials.add(material.with_alpha_mode(AlphaMode::Blend));
            commands
                .entity(entity)
                .insert((Mesh3d(mesh), MeshMaterial3d(material)));
        } else if let Some(material) = standard {
            let Some(mut material) = standard_materials.get(&material.0).cloned() else {
                continue;
            };
            if surface.is_some() && material.alpha_mode == AlphaMode::Blend && material.unlit {
                continue;
            }
            material.base_color = material.base_color.with_alpha(OPACITY);
            material.alpha_mode = AlphaMode::Blend;
            material.unlit = true;
            commands
                .entity(entity)
                .insert(MeshMaterial3d(standard_materials.add(material)));
        }
        commands.entity(entity).insert((
            GhostSurface(ghost_mesh),
            NotShadowCaster,
            NotShadowReceiver,
            Pickable::IGNORE,
        ));
    }
}

fn actor_pose(size: UVec3, rotation: FixedActorRotation) -> Transform {
    let size = rotation.size(size).as_vec3();
    Transform::from_translation(size * Vec3::new(0.5, 0.0, 0.5))
        .with_rotation(rotation.quaternion())
}

pub(crate) fn show_placement(
    mut commands: Commands,
    targets: Query<&GhostTarget>,
    live: Query<(), With<GhostRoot>>,
    clipboard: Res<Clipboard>,
    mut meshes: GhostMeshes,
    mut active: Local<ActiveGhost>,
) {
    let Some(target) = targets.single().ok().filter(|_| !clipboard.is_pasting()) else {
        if let Some(entity) = active.entity.filter(|entity| live.contains(*entity)) {
            commands.entity(entity).insert(Visibility::Hidden);
        }
        return;
    };
    let transform = Transform::from_translation(target.pos.as_vec3());
    if let Some(entity) = active.entity.take().filter(|entity| live.contains(*entity)) {
        if active.model.as_ref() == Some(&target.model) {
            commands.entity(entity).insert((
                ChildOf(target.world),
                transform,
                Visibility::Inherited,
            ));
            active.entity = Some(entity);
            return;
        }
        commands.entity(entity).despawn();
    }
    let entity = commands
        .spawn((
            GhostRoot,
            ChildOf(target.world),
            transform,
            Visibility::Inherited,
        ))
        .id();
    if meshes.spawn(&mut commands, entity, &target.model) {
        active.entity = Some(entity);
        active.model = Some(target.model.clone());
    } else {
        commands.entity(entity).despawn();
    }
}

#[derive(Component)]
pub(crate) struct GhostRoot;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_actor_mesh_pivots_at_the_center_of_its_rotated_footprint() {
        let pose = actor_pose(UVec3::new(3, 2, 1), FixedActorRotation::Left);
        assert_eq!(pose.translation, Vec3::new(0.5, 0.0, 1.5));
        assert!((pose.rotation * Vec3::X).abs_diff_eq(Vec3::Z, 0.00001));
    }
}
