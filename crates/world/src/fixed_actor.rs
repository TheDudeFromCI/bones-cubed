//! Actor instances anchored to a block slot and owned by their chunk.

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bones_cubed_actor::{asset::Actor, scene::ActorInstance};
use bones_cubed_block::{asset::Block, models::BlockModel};

use crate::{chunk::BChunk, pos::LocalPos};

/// Identifies the block slot that owns this actor. The entity is a direct
/// child of the chunk and its transform starts at the slot's bottom center.
/// Gameplay components on the entity hold per-instance state.
#[derive(Debug, Component, Reflect)]
#[type_path = "bones_cubed::world::fixed_actor"]
pub struct FixedActor {
    pos: LocalPos,
}

impl FixedActor {
    /// Gets the anchor position in the parent chunk.
    pub fn pos(&self) -> LocalPos {
        self.pos
    }
}

/// Associates each registered actor definition with an invisible block type.
///
/// Place the returned block handle in a chunk to spawn an instance. Edit the
/// backing block or dispose of the chunk to despawn it. Rendering requires the
/// actor plugin, which the top-level Bones Cubed plugin installs.
#[derive(Default, Resource)]
pub struct FixedActorTypes {
    markers: HashMap<AssetId<Actor>, Handle<Block>>,
    actors: HashMap<AssetId<Block>, Handle<Actor>>,
}

impl FixedActorTypes {
    /// Gets the actor definition associated with a backing block.
    pub fn actor(&self, block: &Handle<Block>) -> Option<&Handle<Actor>> {
        self.actors.get(&block.id())
    }

    /// Registers an actor and returns its backing block. Registering the same
    /// actor again returns the existing block handle.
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
                self.actors.insert(marker.id(), actor);
                marker
            })
            .clone()
    }
}

pub(super) fn sync_fixed_actors(
    types: Res<FixedActorTypes>,
    mut chunks: Query<(Entity, &mut BChunk), Changed<BChunk>>,
    mut commands: Commands,
) {
    for (chunk_entity, mut chunk) in &mut chunks {
        let chunk = chunk.bypass_change_detection();
        for actor in chunk.removed_fixed_actors.drain(..) {
            commands.entity(actor).try_despawn();
        }

        if !chunk
            .unique_block_types()
            .any(|block| types.actor(block).is_some())
        {
            continue;
        }

        let mut spawned = Vec::new();
        for (pos, block) in chunk.blocks() {
            let Some(actor) = types.actor(block) else {
                continue;
            };
            if chunk.fixed_actors.contains_key(&pos) {
                continue;
            }

            let entity = commands
                .spawn((
                    ChildOf(chunk_entity),
                    FixedActor { pos },
                    ActorInstance(actor.clone()),
                    Transform::from_translation(pos.as_vec3() + Vec3::new(0.5, 0.0, 0.5)),
                ))
                .id();
            spawned.push((pos, entity));
        }
        chunk.fixed_actors.extend(spawned);
    }
}

pub(super) fn discard_fixed_actors(
    trigger: On<Discard<BChunk>>,
    chunks: Query<&BChunk>,
    mut commands: Commands,
) {
    if let Ok(chunk) = chunks.get(trigger.entity) {
        for &actor in chunk
            .fixed_actors
            .values()
            .chain(&chunk.removed_fixed_actors)
        {
            commands.entity(actor).try_despawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::{
        param::{BChunkReader, BChunkWriter},
        pos::ChunkPos,
        world::{self, BWorld},
    };

    #[derive(Component)]
    struct Open;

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
