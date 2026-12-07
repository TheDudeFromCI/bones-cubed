//! Write blocks and fixed actors for an edit, and record what changed.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bones_cubed_actor::ActorUuid;
use bones_cubed_block::asset::Block;
use bones_cubed_world::deletion::MarkedForDeletion;
use bones_cubed_world::fixed_actor::{FixedActor, FixedActorTypes};
use bones_cubed_world::param::BChunkWriter;
use bones_cubed_world::pos::BlockPos;
use bones_cubed_world::world::BWorld;

use crate::change::{ActorChange, ChangeSet, FixedActorRecord, Recorder, cell_pos};

/// The parts of the ECS world edits write through.
#[derive(SystemParam)]
pub(crate) struct EditParams<'w, 's> {
    chunks: BChunkWriter<'w, 's>,
    actors: Query<'w, 's, (&'static FixedActor, &'static ActorUuid)>,
    commands: Commands<'w, 's>,
    fixed_types: Res<'w, FixedActorTypes>,
}

/// What an edit sees of its world. Every change is recorded for undo.
///
/// Writes to chunks that are not loaded are clipped: they are skipped and
/// counted. By the time an edit runs, its chunks are loaded unless they could
/// not be loaded or created (see [`EditQueue`](crate::queue::EditQueue)).
pub struct EditWriter<'a, 'w, 's> {
    world: &'a BWorld,
    params: &'a mut EditParams<'w, 's>,
    air: &'a Handle<Block>,
    recorder: Recorder,
    clipped: usize,
    changed: usize,
}

/// What happened to one cell write.
enum Write {
    Changed,
    Unchanged,
    Clipped,
}

impl<'a, 'w, 's> EditWriter<'a, 'w, 's> {
    pub(crate) fn new(
        world: &'a BWorld,
        params: &'a mut EditParams<'w, 's>,
        air: &'a Handle<Block>,
    ) -> Self {
        Self {
            world,
            params,
            air,
            recorder: Recorder::default(),
            clipped: 0,
            changed: 0,
        }
    }

    /// The world's air block.
    pub fn air(&self) -> &Handle<Block> {
        self.air
    }

    /// The block at a position, or `None` if its chunk is not loaded.
    pub fn get_block(&mut self, pos: BlockPos) -> Option<Handle<Block>> {
        let chunk = self.world.get_chunk(pos.chunk_pos())?;
        let chunk = self.params.chunks.chunk_mut(chunk).ok()?;
        Some(chunk.get_block(pos.local_pos()).clone())
    }

    /// The fixed actor occupying a cell, if any.
    pub fn fixed_actor_at(&mut self, pos: BlockPos) -> Option<Entity> {
        let chunk = self.world.get_chunk(pos.chunk_pos())?;
        self.params
            .chunks
            .chunk_mut(chunk)
            .ok()?
            .get_fixed_actor(pos.local_pos())
    }

    /// Calls `choose` with the block at `pos` and writes the block it returns.
    /// Returns whether the cell changed.
    ///
    /// The cell is left alone when `choose` returns `None` or the current
    /// block, when a fixed actor occupies it, or when the new block is a fixed
    /// actor's marker (place those with [`Self::place_fixed_actor`]). A cell
    /// in a chunk that is not loaded is clipped.
    pub fn modify(
        &mut self,
        pos: BlockPos,
        choose: impl FnOnce(&Handle<Block>) -> Option<Handle<Block>>,
    ) -> bool {
        let Some(chunk) = self.world.get_chunk(pos.chunk_pos()) else {
            self.clipped += 1;
            return false;
        };
        let Ok(mut writer) = self.params.chunks.chunk_mut(chunk) else {
            self.clipped += 1;
            return false;
        };
        let local = pos.local_pos();
        if writer.get_fixed_actor(local).is_some() {
            return false;
        }
        let current = writer.get_block(local).clone();
        let Some(block) = choose(&current) else {
            return false;
        };
        if block == current || self.params.fixed_types.actor(&block).is_some() {
            return false;
        }
        writer.set_block(local, &block);
        self.recorder
            .block(pos.chunk_pos(), local, &current, &block);
        self.changed += 1;
        true
    }

    /// Sets a block. See [`Self::modify`].
    pub fn set_block(&mut self, pos: BlockPos, block: &Handle<Block>) -> bool {
        self.modify(pos, |_| Some(block.clone()))
    }

    /// Places a registered fixed actor with its anchor (minimum corner) at
    /// `anchor`. Every cell of its footprint must be air and loaded. Returns
    /// the new actor entity, which spawns when commands apply.
    pub fn place_fixed_actor(&mut self, anchor: BlockPos, block: &Handle<Block>) -> Option<Entity> {
        self.place(anchor, block, ActorUuid::default())
    }

    fn place(
        &mut self,
        anchor: BlockPos,
        block: &Handle<Block>,
        uuid: ActorUuid,
    ) -> Option<Entity> {
        let size = self.params.fixed_types.size(block)?;
        let record = FixedActorRecord {
            anchor,
            block: block.clone(),
            size,
            uuid,
        };
        if record
            .chunks()
            .any(|chunk| self.world.get_chunk(chunk).is_none())
        {
            self.clipped += 1;
            return None;
        }
        let entity = self
            .params
            .chunks
            .try_place_fixed_actor(self.world, anchor, block, self.air, uuid)?;
        self.recorder.actor(ActorChange::Placed(record));
        self.changed += 1;
        Some(entity)
    }

    /// Removes the fixed actor occupying `pos` and deletes it from the world
    /// file. Every cell of its footprint becomes the block it replaced.
    /// Returns whether an actor was removed.
    pub fn remove_fixed_actor(&mut self, pos: BlockPos) -> bool {
        let Some(entity) = self.fixed_actor_at(pos) else {
            return false;
        };
        let Ok((fixed, &uuid)) = self.params.actors.get(entity) else {
            return false;
        };
        let size = fixed.size();
        let replacement = fixed.replacement_block().unwrap_or(self.air).clone();
        // The anchor is the minimum corner of the cells the actor occupies.
        let mut anchor = pos;
        for axis in [IVec3::X, IVec3::Y, IVec3::Z] {
            while self.fixed_actor_at(BlockPos(*anchor - axis)) == Some(entity) {
                anchor = BlockPos(*anchor - axis);
            }
        }
        let Some(block) = self.get_block(anchor) else {
            return false;
        };
        let record = FixedActorRecord {
            anchor,
            block,
            size,
            uuid,
        };
        let max = BlockPos(*anchor + size.as_ivec3() - IVec3::ONE);
        for cell in crate::shape::BlockBox::from_corners(anchor, max).blocks() {
            if let Some(chunk) = self.world.get_chunk(cell.chunk_pos())
                && let Ok(mut writer) = self.params.chunks.chunk_mut(chunk)
            {
                writer.set_block(cell.local_pos(), &replacement);
            }
        }
        self.params
            .commands
            .entity(entity)
            .insert(MarkedForDeletion)
            .despawn();
        self.recorder.actor(ActorChange::Removed(record));
        self.changed += 1;
        true
    }

    /// Writes a recorded change set forward (redo) or backward (undo).
    pub(crate) fn replay(&mut self, changes: &ChangeSet, undo: bool) {
        let mut actors: Vec<_> = changes.actor_changes().iter().collect();
        if undo {
            actors.reverse();
        }
        let blocks = |writer: &mut Self| {
            for chunk in changes.chunk_changes() {
                for cell in &chunk.cells {
                    let key = if undo { cell.before } else { cell.after };
                    let block = &chunk.palette[usize::from(key)];
                    match writer.write_raw(cell_pos(chunk.pos, cell.index), block) {
                        Write::Changed => writer.changed += 1,
                        Write::Unchanged => {}
                        Write::Clipped => writer.clipped += 1,
                    }
                }
            }
        };
        if !undo {
            blocks(self);
        }
        for change in actors {
            let (record, place) = match (change, undo) {
                (ActorChange::Placed(record), false) | (ActorChange::Removed(record), true) => {
                    (record, true)
                }
                (ActorChange::Placed(record), true) | (ActorChange::Removed(record), false) => {
                    (record, false)
                }
            };
            if place {
                self.place(record.anchor, &record.block, record.uuid);
            } else {
                self.remove_fixed_actor(record.anchor);
            }
        }
        if undo {
            blocks(self);
        }
    }

    /// Writes a block without recording it. Cells held by a fixed actor are
    /// left alone.
    fn write_raw(&mut self, pos: BlockPos, block: &Handle<Block>) -> Write {
        let Some(chunk) = self.world.get_chunk(pos.chunk_pos()) else {
            return Write::Clipped;
        };
        let Ok(mut writer) = self.params.chunks.chunk_mut(chunk) else {
            return Write::Clipped;
        };
        let local = pos.local_pos();
        if writer.get_fixed_actor(local).is_some() || writer.get_block(local) == block {
            return Write::Unchanged;
        }
        writer.set_block(local, block);
        Write::Changed
    }

    pub(crate) fn finish(self) -> (ChangeSet, usize, usize) {
        (self.recorder.finish(), self.changed, self.clipped)
    }
}
