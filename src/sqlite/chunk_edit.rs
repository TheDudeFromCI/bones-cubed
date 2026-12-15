//! Undoable creation and deletion of chunks in an open world file.

use bevy::prelude::*;

use super::runtime::{
    actor_position,
    belongs_to_world,
    footprint_chunks,
    generated_chunk,
    insert_state,
    loaded_chunk,
    prepare_chunk,
    restore_fixed,
    saved_logical_pos,
    saved_uuid,
    snapshot,
    spawn_unsaved_chunk,
};
use super::storage::LoadBatch;
use super::{ChunkData, Result, SqliteWorld, WorldFileError};
use crate::actor::scene::ActorInstance;
use crate::edit::queue::WorldEdit;
use crate::world::deletion::MarkedForDeletion;
use crate::world::pos::ChunkPos;

/// Creates or removes one chunk in a SQLite world through the edit queue.
pub struct ChunkEdit {
    pos: ChunkPos,
    action: Action,
}

enum Action {
    Create,
    Remove,
    Restore(LoadBatch),
}

impl ChunkEdit {
    /// Creates a missing chunk using the world's generator.
    pub fn create(pos: ChunkPos) -> Self {
        Self {
            pos,
            action: Action::Create,
        }
    }

    /// Deletes a loaded chunk and its actors, saving their contents for undo.
    pub fn remove(pos: ChunkPos) -> Self {
        Self {
            pos,
            action: Action::Remove,
        }
    }

    fn apply(&self, ecs: &mut World, world: Entity) -> Result<Option<Action>> {
        let file = ecs
            .get::<SqliteWorld>(world)
            .ok_or(WorldFileError::NotOpen)?;
        file.check_open()?;
        let loaded = loaded_chunk(ecs, world, self.pos);
        match &self.action {
            Action::Create => {
                let deleting = file.pending_chunk_deletes.contains(&self.pos)
                    || file
                        .saves
                        .values()
                        .any(|save| save.deleted_chunks.contains(&self.pos));
                if loaded.is_some() || (file.contains_chunk(self.pos) && !deleting) {
                    return Ok(None);
                }
                let chunk = generated_chunk(file, self.pos)?;
                spawn_unsaved_chunk(ecs, world, chunk);
                cancel_chunk_deletion(ecs, world, self.pos);
                Ok(Some(Action::Remove))
            }
            Action::Remove => match loaded {
                Some(chunk) => Ok(Some(Action::Restore(remove(ecs, world, self.pos, chunk)?))),
                None => Ok(None),
            },
            Action::Restore(batch) => {
                restore(ecs, world, batch)?;
                Ok(Some(Action::Remove))
            }
        }
    }
}

impl WorldEdit for ChunkEdit {
    fn toggle(&mut self, ecs: &mut World, world: Entity) -> std::result::Result<bool, String> {
        match self.apply(ecs, world).map_err(|error| error.to_string())? {
            Some(next) => {
                self.action = next;
                Ok(true)
            }
            None => Ok(false),
        }
    }
}

fn remove(ecs: &mut World, world: Entity, pos: ChunkPos, chunk: Entity) -> Result<LoadBatch> {
    let mut query = ecs.query_filtered::<(Entity, &ChildOf), With<ActorInstance>>();
    let mut actors = Vec::new();
    for (entity, parent) in query.iter(ecs) {
        if !belongs_to_world(ecs, parent.parent(), world) {
            continue;
        }
        let (actor_chunk, _, fixed) = actor_position(ecs, &ecs.entity(entity))?;
        let touches = match fixed {
            Some((anchor, actor)) => {
                footprint_chunks(anchor, actor.size())?.any(|part| part == pos)
            }
            None => actor_chunk == pos || parent.parent() == chunk,
        };
        if touches {
            actors.push(entity);
        }
    }
    let file = ecs.get::<SqliteWorld>(world).unwrap();
    let (mut batch, _) = snapshot(ecs, file, vec![pos], actors.clone(), false)?;
    let chunk_row = batch.chunks.pop().unwrap();

    // The chunk observer records the chunk and its related actors as deleted.
    // Free actors can also be parented directly to the world.
    ecs.entity_mut(chunk).insert(MarkedForDeletion);
    ecs.despawn(chunk);
    for actor in actors {
        if let Ok(mut entity) = ecs.get_entity_mut(actor) {
            entity.insert(MarkedForDeletion);
            entity.despawn();
        }
    }
    Ok(LoadBatch {
        deleted_actors: Vec::new(),
        chunk: chunk_row,
        actors: batch.actors,
    })
}

fn restore(ecs: &mut World, world: Entity, batch: &LoadBatch) -> Result<()> {
    let file = ecs.get::<SqliteWorld>(world).unwrap();
    let (chunk, free, fixed) = prepare_chunk(ecs, file, super::RequestId(0), batch)?
        .ok_or(WorldFileError::Invalid("chunk assets are still loading"))?;
    let pos = batch.chunk.pos;
    let chunk = spawn_unsaved_chunk(ecs, world, chunk);
    ecs.entity_mut(chunk)
        .insert(ChunkData::from_map(batch.chunk.data.clone()));
    for actor in &fixed {
        let result = restore_fixed(ecs, world, actor).and_then(|entity| {
            entity.ok_or(WorldFileError::Invalid(
                "actor footprint chunks are missing",
            ))
        });
        if let Err(error) = result {
            // Discarding the chunk also discards actors already restored
            // into its footprint and clears their cells in neighbouring chunks.
            ecs.despawn(chunk);
            return Err(error);
        }
    }
    for (row, actor, state) in free {
        let mut entity = ecs.spawn((
            ChildOf(world),
            ActorInstance(actor),
            saved_uuid(&row),
            saved_logical_pos(&row),
        ));
        insert_state(&mut entity, &row, state);
    }
    cancel_chunk_deletion(ecs, world, pos);
    Ok(())
}

fn cancel_chunk_deletion(ecs: &mut World, world: Entity, pos: ChunkPos) {
    ecs.get_mut::<SqliteWorld>(world)
        .unwrap()
        .pending_chunk_deletes
        .remove(&pos);
}
