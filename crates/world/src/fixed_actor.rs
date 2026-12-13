//! Actor instances anchored to the voxel grid.

use std::f32::consts::FRAC_PI_2;

use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bones_cubed_actor::ActorUuid;
use bones_cubed_actor::asset::Actor;
use bones_cubed_actor::scene::ActorInstance;
use bones_cubed_block::asset::Block;
use bones_cubed_block::models::BlockModel;

use crate::chunk::{BChunk, RenderOnlyChunk};
use crate::deletion::MarkedForDeletion;
use crate::logical_pos::LogicalPos;
use crate::param::BChunkWriter;
use crate::pos::{BlockPos, LocalPos};

/// A horizontal orientation in quarter turns. A positive turn takes +X to +Z.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Reflect)]
#[repr(u8)]
pub enum FixedActorRotation {
    #[default]
    None,
    Left,
    Half,
    Right,
}

impl FixedActorRotation {
    /// Wraps any whole number of quarter turns into a grid orientation.
    pub const fn new(turns: i32) -> Self {
        match turns.rem_euclid(4) {
            1 => Self::Left,
            2 => Self::Half,
            3 => Self::Right,
            _ => Self::None,
        }
    }

    /// The number of positive turns, from zero to three.
    pub const fn turns(self) -> u8 {
        self as u8
    }

    /// Composes this orientation with another turn.
    pub const fn then(self, turn: Self) -> Self {
        Self::new(self as i32 + turn as i32)
    }

    /// Rotates dimensions while keeping their minimum corner as the anchor.
    pub fn size(self, size: UVec3) -> UVec3 {
        match self {
            Self::Left | Self::Right => UVec3::new(size.z, size.y, size.x),
            _ => size,
        }
    }

    /// Gets the equivalent rotation for a Bevy transform.
    pub fn quaternion(self) -> Quat {
        match self {
            Self::None => Quat::IDENTITY,
            Self::Left => Quat::from_rotation_y(-FRAC_PI_2),
            Self::Half => Quat::from_xyzw(0.0, 1.0, 0.0, 0.0),
            Self::Right => Quat::from_rotation_y(FRAC_PI_2),
        }
    }
}

/// Identifies the anchor and size of an actor on the voxel grid. The entity
/// is a child of the anchor chunk, at the bottom center of its footprint.
/// Its [`LogicalPos`] is the anchor in world coordinates. Gameplay components
/// on the entity hold per-instance state.
#[derive(Debug, Component, Reflect)]
#[type_path = "bones_cubed::world::fixed_actor"]
pub struct FixedActor {
    pos: LocalPos,
    size: UVec3,
    rotation: FixedActorRotation,
    #[reflect(ignore)]
    footprint: Option<Footprint>,
}

impl FixedActor {
    #[cfg(test)]
    pub(crate) fn new_for_test(pos: LocalPos, size: UVec3) -> Self {
        Self {
            pos,
            size,
            rotation: FixedActorRotation::None,
            footprint: None,
        }
    }

    /// Gets the anchor position in the parent chunk.
    pub fn pos(&self) -> LocalPos {
        self.pos
    }

    /// Gets the occupied dimensions along X, Y and Z.
    pub fn size(&self) -> UVec3 {
        self.size
    }

    /// Gets the orientation used when the footprint was reserved.
    pub fn rotation(&self) -> FixedActorRotation {
        self.rotation
    }

    pub(crate) fn footprint(&self) -> Option<&Footprint> {
        self.footprint.as_ref()
    }

    pub(crate) fn turn(
        &mut self,
        transform: &mut Transform,
        size: UVec3,
        rotation: FixedActorRotation,
        footprint: Option<Footprint>,
    ) {
        let delta = (size.as_vec3() - self.size.as_vec3()) * Vec3::new(0.5, 0.0, 0.5);
        transform.translation += delta;
        transform.rotation = rotation.quaternion();
        self.size = size;
        self.rotation = rotation;
        if let Some(footprint) = footprint {
            self.footprint = Some(footprint);
        }
    }

    /// The block replaced by an explicitly reserved footprint.
    pub fn replacement_block(&self) -> Option<&Handle<Block>> {
        self.footprint.as_ref().map(|footprint| &footprint.air)
    }
}

#[derive(Debug)]
pub(crate) struct Footprint {
    pub cells: Vec<(Entity, LocalPos)>,
    pub air: Handle<Block>,
}

impl Footprint {
    pub fn plan(
        anchor: IVec3,
        size: UVec3,
        air: &Handle<Block>,
        cell_at: impl FnMut(IVec3) -> Option<(Entity, LocalPos)>,
    ) -> Option<Self> {
        Some(Self {
            cells: footprint_positions(anchor, size)?
                .map(cell_at)
                .collect::<Option<_>>()?,
            air: air.clone(),
        })
    }
}

pub(crate) fn spawn_fixed_actor(
    commands: &mut Commands,
    chunk: Entity,
    anchor: BlockPos,
    actor: &Handle<Actor>,
    (size, rotation): (UVec3, FixedActorRotation),
    footprint: Option<Footprint>,
    uuid: ActorUuid,
) -> Entity {
    let pos = anchor.local_pos();
    let center = Vec3::new(size.x as f32 * 0.5, 0.0, size.z as f32 * 0.5);
    commands
        .spawn((
            ChildOf(chunk),
            FixedActor {
                pos,
                size,
                rotation,
                footprint,
            },
            ActorInstance(actor.clone()),
            uuid,
            LogicalPos(anchor),
            Transform::from_translation(pos.as_vec3() + center)
                .with_rotation(rotation.quaternion()),
        ))
        .id()
}

fn footprint_positions(anchor: IVec3, size: UVec3) -> Option<impl Iterator<Item = IVec3>> {
    let end =
        |start: i32, length: u32| i32::try_from(i64::from(start) + i64::from(length) - 1).ok();
    let max_x = end(anchor.x, size.x)?;
    let max_y = end(anchor.y, size.y)?;
    let max_z = end(anchor.z, size.z)?;
    Some((anchor.z ..= max_z).flat_map(move |z| {
        (anchor.y ..= max_y)
            .flat_map(move |y| (anchor.x ..= max_x).map(move |x| IVec3::new(x, y, z)))
    }))
}

/// Associates each registered actor definition with an invisible block type.
///
/// Use [`BChunkWriter::try_place_block`] to place a marker with its full
/// footprint. Writing any block over an occupied cell deletes the instance
/// (it is despawned with [`MarkedForDeletion`]) and sets the rest of its
/// footprint to the air block used at placement. Discarding one of its chunks
/// despawns it without deleting it.
#[derive(Default, Resource)]
pub struct FixedActorTypes {
    markers: HashMap<AssetId<Actor>, Handle<Block>>,
    actors: HashMap<AssetId<Block>, (Handle<Actor>, UVec3)>,
}

impl FixedActorTypes {
    /// Gets the actor definition associated with a backing block.
    pub fn actor(&self, block: &Handle<Block>) -> Option<&Handle<Actor>> {
        self.actors.get(&block.id()).map(|(actor, _)| actor)
    }

    /// Gets the backing block of a registered actor definition.
    pub fn marker(&self, actor: &Handle<Actor>) -> Option<&Handle<Block>> {
        self.markers.get(&actor.id())
    }

    /// Gets the footprint of a fixed actor's backing block.
    pub fn size(&self, block: &Handle<Block>) -> Option<UVec3> {
        self.actors.get(&block.id()).map(|(_, size)| *size)
    }

    pub(crate) fn multi_cell_actor(
        &self,
        block: &Handle<Block>,
    ) -> Option<(&Handle<Actor>, UVec3)> {
        let (actor, size) = self.actors.get(&block.id())?;
        (*size != UVec3::ONE).then_some((actor, *size))
    }

    /// Registers an actor with a one-cell footprint and returns its backing
    /// block. If already registered, returns the existing block handle.
    pub fn register(
        &mut self,
        blocks: &mut Assets<Block>,
        actor: Handle<Actor>,
        name: impl Into<Box<str>>,
    ) -> Handle<Block> {
        self.markers
            .entry(actor.id())
            .or_insert_with(|| {
                let marker = blocks.add(Block::new(name, BlockModel::Empty));
                self.actors.insert(marker.id(), (actor, UVec3::ONE));
                marker
            })
            .clone()
    }

    /// Registers an actor with the given dimensions. Re-registering an actor
    /// updates its size for future placements and keeps its existing handle.
    /// Panics if any dimension is zero.
    pub fn register_sized(
        &mut self,
        blocks: &mut Assets<Block>,
        actor: Handle<Actor>,
        name: impl Into<Box<str>>,
        size: UVec3,
    ) -> Handle<Block> {
        assert!(
            size.min_element() > 0,
            "fixed actor dimensions must be positive"
        );
        let marker = self.register(blocks, actor, name);
        self.actors.get_mut(&marker.id()).unwrap().1 = size;
        marker
    }
}

pub(super) fn sync_fixed_actors(
    types: Res<FixedActorTypes>,
    mut chunks: Query<(Entity, &mut BChunk), (Changed<BChunk>, Without<RenderOnlyChunk>)>,
    mut commands: Commands,
) {
    for (chunk_entity, mut chunk) in &mut chunks {
        let chunk_data = chunk.bypass_change_detection();
        // A block written over an occupied cell deletes the actor. Its
        // footprint is cleared when it is discarded.
        for actor in chunk_data.removed_fixed_actors.drain() {
            commands
                .entity(actor)
                .try_insert(MarkedForDeletion)
                .try_despawn();
        }

        if !chunk_data
            .unique_block_types()
            .any(|block| types.size(block) == Some(UVec3::ONE))
        {
            continue;
        }

        let mut spawned = Vec::new();
        for (pos, block) in chunk_data.blocks() {
            if let Some((actor, UVec3::ONE)) = types.actors.get(&block.id())
                && !chunk_data.fixed_actors.contains_key(&pos)
            {
                let entity = spawn_fixed_actor(
                    &mut commands,
                    chunk_entity,
                    chunk_data.pos().block_pos(pos),
                    actor,
                    (UVec3::ONE, FixedActorRotation::None),
                    None,
                    ActorUuid::default(),
                );
                spawned.push((pos, entity));
            }
        }
        if !spawned.is_empty() {
            chunk_data.fixed_actors.extend(spawned);
            chunk.set_changed();
        }
    }
}

pub(super) fn clear_fixed_actor_footprint(
    trigger: On<Discard<FixedActor>>,
    actors: Query<&FixedActor>,
    mut chunks: BChunkWriter,
) {
    let Ok(actor) = actors.get(trigger.entity) else {
        return;
    };
    let Some(footprint) = &actor.footprint else {
        return;
    };
    for &(chunk, pos) in &footprint.cells {
        if let Ok(mut chunk) = chunks.chunk_mut(chunk) {
            chunk.clear_fixed_actor(pos, trigger.entity, &footprint.air);
        }
    }
}

pub(super) fn discard_fixed_actors(
    trigger: On<Discard<BChunk>>,
    chunks: Query<&BChunk>,
    mut commands: Commands,
) {
    if let Ok(chunk) = chunks.get(trigger.entity) {
        // Actors overwritten before this sync were deleted; the rest unload
        // with the chunk.
        for &actor in &chunk.removed_fixed_actors {
            commands
                .entity(actor)
                .try_insert(MarkedForDeletion)
                .try_despawn();
        }
        let actors: HashSet<_> = chunk
            .fixed_actors
            .values()
            .copied()
            .filter(|actor| !chunk.removed_fixed_actors.contains(actor))
            .collect();
        for actor in actors {
            commands.entity(actor).try_despawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::param::{BChunkReader, BChunkWriter};
    use crate::pos::{BlockPos, ChunkPos};
    use crate::world::{self, BWorld};

    #[derive(Component)]
    struct Open;

    #[test]
    fn footprint_is_atomic_and_clears_across_chunks() {
        let mut app = App::new();
        let mut types = FixedActorTypes::default();
        let mut blocks = Assets::<Block>::default();
        let air = blocks.add(Block::new("Air", BlockModel::Empty));
        let replacement = blocks.add(Block::new("Replacement", BlockModel::Empty));
        let size = UVec3::new(1, 2, 1);
        let marker = types.register_sized(&mut blocks, Handle::default(), "Door", size);
        app.insert_resource(blocks)
            .insert_resource(types)
            .add_systems(Update, sync_fixed_actors)
            .add_observer(discard_fixed_actors)
            .add_observer(clear_fixed_actor_footprint)
            .add_observer(world::chunk_spawned)
            .add_observer(world::chunk_despawned);

        let anchor = BlockPos::new(3, -1, 6);
        let top = BlockPos::new(3, 0, 6);
        let world = app.world_mut().spawn(BWorld::default()).id();
        let lower = app
            .world_mut()
            .spawn((ChildOf(world), BChunk::new(anchor.chunk_pos(), air.clone())))
            .id();
        let place = |app: &mut App| {
            let (air, marker) = (air.clone(), marker.clone());
            app.world_mut()
                .run_system_once(move |worlds: Query<&BWorld>, mut writer: BChunkWriter| {
                    writer.try_place_block(worlds.get(world).unwrap(), anchor, &marker, &air)
                })
                .unwrap()
        };
        assert!(!place(&mut app));
        assert_eq!(
            app.world()
                .get::<BChunk>(lower)
                .unwrap()
                .get_block(anchor.local_pos()),
            &air
        );

        let mut upper_chunk = BChunk::new(top.chunk_pos(), air.clone());
        upper_chunk.set_block_unchecked(top.local_pos(), &replacement);
        let upper = app.world_mut().spawn((ChildOf(world), upper_chunk)).id();
        assert!(!place(&mut app));
        assert_eq!(
            app.world()
                .get::<BChunk>(lower)
                .unwrap()
                .get_block(anchor.local_pos()),
            &air
        );

        let edit = |app: &mut App, chunk, pos, block: &Handle<Block>| {
            let block = block.clone();
            app.world_mut()
                .run_system_once(move |mut writer: BChunkWriter| {
                    writer.chunk_mut(chunk).unwrap().set_block(pos, &block);
                })
                .unwrap();
        };
        edit(&mut app, upper, top.local_pos(), &air);
        for (changed, changed_pos, remaining, remaining_pos) in [
            (upper, top.local_pos(), lower, anchor.local_pos()),
            (lower, anchor.local_pos(), upper, top.local_pos()),
        ] {
            assert!(place(&mut app));
            app.update();
            let lower_chunk = app.world().get::<BChunk>(lower).unwrap();
            let upper_chunk = app.world().get::<BChunk>(upper).unwrap();
            let actor = lower_chunk.get_fixed_actor(anchor.local_pos()).unwrap();
            assert_eq!(upper_chunk.get_fixed_actor(top.local_pos()), Some(actor));
            assert_eq!(lower_chunk.get_block(anchor.local_pos()), &marker);
            assert_eq!(upper_chunk.get_block(top.local_pos()), &marker);
            assert_eq!(app.world().get::<FixedActor>(actor).unwrap().size(), size);
            assert_eq!(app.world().get::<ChildOf>(actor).unwrap().parent(), lower);

            edit(&mut app, changed, changed_pos, &replacement);
            app.update();
            assert!(app.world().get_entity(actor).is_err());
            let occupied = app.world().get::<BChunk>(remaining).unwrap();
            assert!(occupied.get_fixed_actor(remaining_pos).is_none());
            assert_eq!(occupied.get_block(remaining_pos), &air);
            assert_eq!(
                app.world()
                    .get::<BChunk>(changed)
                    .unwrap()
                    .get_block(changed_pos),
                &replacement
            );
            edit(&mut app, changed, changed_pos, &air);
        }

        assert!(place(&mut app));
        app.update();
        let actor = app
            .world()
            .get::<BChunk>(lower)
            .unwrap()
            .get_fixed_actor(anchor.local_pos())
            .unwrap();
        app.world_mut().despawn(upper);
        app.update();
        assert!(app.world().get_entity(actor).is_err());
        assert_eq!(
            app.world()
                .get::<BChunk>(lower)
                .unwrap()
                .get_block(anchor.local_pos()),
            &air
        );

        let upper = app
            .world_mut()
            .spawn((ChildOf(world), BChunk::new(top.chunk_pos(), air.clone())))
            .id();
        assert!(place(&mut app));
        app.update();
        app.world_mut().despawn(lower);
        app.update();
        let surviving_chunk = app.world().get::<BChunk>(upper).unwrap();
        assert_eq!(surviving_chunk.get_block(top.local_pos()), &air);
        assert!(surviving_chunk.get_fixed_actor(top.local_pos()).is_none());
    }

    #[test]
    fn backing_block_owns_the_actor_and_its_state() {
        let mut app = App::new();
        let mut types = FixedActorTypes::default();
        let mut blocks = Assets::<Block>::default();
        let air = blocks.add(Block::new("Air", BlockModel::Empty));
        let other = blocks.add(Block::new("Other", BlockModel::Empty));
        let actor = Handle::<Actor>::default();
        let marker = types.register(&mut blocks, actor.clone(), "Door");
        assert_eq!(marker, types.register(&mut blocks, actor, "Door"));
        assert!(blocks.get(&marker).unwrap().model().is_empty());

        app.insert_resource(blocks)
            .insert_resource(types)
            .add_systems(Update, sync_fixed_actors)
            .add_observer(discard_fixed_actors)
            .add_observer(world::chunk_spawned)
            .add_observer(world::chunk_despawned);

        let pos = LocalPos::new(15, 8, 12);
        let neighbor = pos.try_add(-IVec3::X).unwrap();
        let mut chunk = BChunk::new(ChunkPos::default(), air.clone());
        chunk.set_block_unchecked(pos, &marker);
        let world_entity = app.world_mut().spawn(BWorld::default()).id();
        let chunk_entity = app.world_mut().spawn((ChildOf(world_entity), chunk)).id();
        app.world_mut()
            .run_system_once(move |reader: BChunkReader| {
                assert!(!reader.chunk(chunk_entity).unwrap().is_empty());
            })
            .unwrap();
        app.update();

        let fixed_actor = |world: &World| {
            world
                .get::<BChunk>(chunk_entity)
                .unwrap()
                .get_fixed_actor(pos)
        };
        let first = fixed_actor(app.world()).unwrap();
        assert_eq!(
            app.world().get::<ChildOf>(first).unwrap().parent(),
            chunk_entity
        );
        assert_eq!(app.world().get::<FixedActor>(first).unwrap().pos(), pos);
        assert_eq!(
            app.world().get::<Transform>(first).unwrap().translation,
            Vec3::new(15.5, 8.0, 12.5),
        );
        app.world_mut().entity_mut(first).insert(Open);

        let (air_block, other_block, marker_block) = (air.clone(), other.clone(), marker.clone());
        app.world_mut()
            .run_system_once(move |mut writer: BChunkWriter| {
                let mut chunk = writer.chunk_mut(chunk_entity).unwrap();
                assert!(!chunk.try_place_block(pos, &other_block, &air_block));
                assert!(chunk.try_place_block(neighbor, &other_block, &air_block));
                assert!(!chunk.try_place_block(neighbor, &marker_block, &air_block));
                chunk.set_block(pos, &marker_block);
            })
            .unwrap();
        app.update();
        assert_eq!(fixed_actor(app.world()), Some(first));
        assert!(app.world().get::<Open>(first).is_some());

        let (air_block, marker_block) = (air.clone(), marker.clone());
        app.world_mut()
            .run_system_once(move |mut writer: BChunkWriter| {
                let mut chunk = writer.chunk_mut(chunk_entity).unwrap();
                chunk.set_block(pos, &air_block);
                assert!(chunk.get_fixed_actor(pos).is_none());
                assert!(chunk.try_place_block(pos, &marker_block, &air_block));
            })
            .unwrap();
        app.update();
        let second = fixed_actor(app.world()).unwrap();
        assert_ne!(first, second);
        assert!(app.world().get_entity(first).is_err());
        assert!(app.world().get::<Open>(second).is_none());

        app.world_mut().entity_mut(chunk_entity).remove::<BChunk>();
        app.update();
        assert!(app.world().get_entity(second).is_err());

        let mut chunk = BChunk::new(ChunkPos::default(), air.clone());
        chunk.set_block_unchecked(pos, &marker);
        app.world_mut().entity_mut(chunk_entity).insert(chunk);
        app.update();
        let third = fixed_actor(app.world()).unwrap();
        let replacement = app
            .world_mut()
            .spawn((ChildOf(world_entity), BChunk::new(ChunkPos::default(), air)))
            .id();
        app.update();
        assert!(app.world().get_entity(chunk_entity).is_err());
        assert!(app.world().get_entity(third).is_err());
        assert_eq!(
            app.world()
                .get::<BWorld>(world_entity)
                .unwrap()
                .get_chunk(ChunkPos::default()),
            Some(replacement),
        );
    }
}
