//! Write blocks and fixed actors for an edit, and record what changed.

use bevy::ecs::system::SystemParam;
use bevy::math::I64Vec3;
use bevy::prelude::*;
use bones_cubed_actor::ActorUuid;
use bones_cubed_block::asset::Block;
use bones_cubed_block::rotation::RotationAxis;
use bones_cubed_world::deletion::MarkedForDeletion;
use bones_cubed_world::fixed_actor::{FixedActor, FixedActorRotation, FixedActorTypes};
use bones_cubed_world::param::BChunkWriter;
use bones_cubed_world::pos::BlockPos;
use bones_cubed_world::world::BWorld;

use crate::change::{ActorChange, ChangeSet, FixedActorRecord, Recorder, cell_pos};
use crate::shape::BlockBox;

/// The parts of the ECS world edits write through.
#[derive(SystemParam)]
pub(crate) struct EditParams<'w, 's> {
    chunks: BChunkWriter<'w, 's>,
    actors: Query<'w, 's, (&'static FixedActor, &'static ActorUuid)>,
    commands: Commands<'w, 's>,
    fixed_types: Res<'w, FixedActorTypes>,
    blocks: Res<'w, Assets<Block>>,
}

/// What an edit sees of its world. Every change is recorded for undo.
///
/// Writes to chunks that are not loaded are clipped: they are skipped and
/// counted. By the time an edit runs, its chunks are loaded unless they could
/// not be loaded or created (see [`EditQueue`](crate::queue::EditQueue)).
/// Writes outside the queue's limit, if it has one, are clipped too.
pub struct EditWriter<'a, 'w, 's> {
    world: &'a BWorld,
    params: &'a mut EditParams<'w, 's>,
    air: &'a Handle<Block>,
    composite: &'a Handle<Block>,
    limit: Option<BlockBox>,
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
        composite: &'a Handle<Block>,
        limit: Option<BlockBox>,
    ) -> Self {
        Self {
            world,
            params,
            air,
            composite,
            limit,
            recorder: Recorder::default(),
            clipped: 0,
            changed: 0,
        }
    }

    /// The world's air block.
    pub fn air(&self) -> &Handle<Block> {
        self.air
    }

    /// The definition of a block, or `None` if it is not loaded. Use it to
    /// read properties such as [`Block::is_solid`].
    pub fn block_asset(&self, block: &Handle<Block>) -> Option<&Block> {
        self.params.blocks.get(block)
    }

    /// The box edits may write in, if the queue has a limit. See
    /// [`EditQueue::set_limit`](crate::queue::EditQueue::set_limit).
    pub fn limit(&self) -> Option<BlockBox> {
        self.limit
    }

    /// The registered fixed actor types.
    pub fn fixed_types(&self) -> &FixedActorTypes {
        &self.params.fixed_types
    }

    /// The block at a position, or `None` if its chunk is not loaded.
    pub fn get_block(&mut self, pos: BlockPos) -> Option<Handle<Block>> {
        self.get_block_with_state(pos).map(|(block, _)| block)
    }

    /// The block and state at a position, or `None` if its chunk is not
    /// loaded.
    pub fn get_block_with_state(&mut self, pos: BlockPos) -> Option<(Handle<Block>, u16)> {
        let chunk = self.world.get_chunk(pos.chunk_pos())?;
        let chunk = self.params.chunks.chunk_mut(chunk).ok()?;
        let (block, state) = chunk.get_block_with_state(pos.local_pos());
        Some((block.clone(), state))
    }

    /// The composite block (`<block:bones3:composite>`).
    pub fn composite(&self) -> &Handle<Block> {
        self.composite
    }

    /// The blocks in a cell: the parts of a composite block, or the cell's
    /// own block and state. Air gives an empty list. Returns `None` if the
    /// chunk is not loaded.
    pub fn parts_at(&mut self, pos: BlockPos) -> Option<Vec<(Handle<Block>, u16)>> {
        let chunk = self.world.get_chunk(pos.chunk_pos())?;
        let chunk = self.params.chunks.chunk_mut(chunk).ok()?;
        let (block, state) = chunk.get_block_with_state(pos.local_pos());
        if block == self.composite {
            return Some(chunk.composition(state).unwrap_or_default().to_vec());
        }
        if block == self.air {
            return Some(Vec::new());
        }
        Some(vec![(block.clone(), state)])
    }

    /// Fills a cell with several blocks as one composite block. With no parts
    /// the cell becomes air, and with one part it holds that block. Composite
    /// blocks in `parts` are replaced by their own parts, and air is left
    /// out. Returns whether the cell changed. See [`Self::modify`].
    ///
    /// The composition is added to the chunk's list, which keeps every
    /// composition it has held so undo can restore them.
    pub fn set_composite(&mut self, pos: BlockPos, parts: Vec<(Handle<Block>, u16)>) -> bool {
        let Some(chunk) = self.world.get_chunk(pos.chunk_pos()) else {
            self.clipped += 1;
            return false;
        };
        let Ok(mut writer) = self.params.chunks.chunk_mut(chunk) else {
            self.clipped += 1;
            return false;
        };
        let mut flat = Vec::with_capacity(parts.len());
        for (block, state) in parts {
            if block == *self.composite {
                flat.extend_from_slice(writer.composition(state).unwrap_or_default());
            } else if block != *self.air && !flat.contains(&(block.clone(), state)) {
                flat.push((block, state));
            }
        }
        let (block, state) = match flat.len() {
            0 => (self.air.clone(), 0),
            1 => flat.pop().unwrap(),
            _ => {
                let Some(index) = writer.add_composition(flat) else {
                    warn!("Chunk {} cannot hold more compositions", pos.chunk_pos());
                    return false;
                };
                (self.composite.clone(), index)
            }
        };
        self.set_block_with_state(pos, &block, state)
    }

    /// Turns the block in a cell 90 degrees around a chunk axis, within its
    /// rotation mode. A composite block turns every part. Returns whether
    /// the cell changed.
    pub fn rotate(&mut self, pos: BlockPos, axis: RotationAxis) -> bool {
        self.rotate_by(pos, axis, 1)
    }

    /// Turns all parts of a cell by signed quarter turns as one change.
    pub fn rotate_by(&mut self, pos: BlockPos, axis: RotationAxis, turns: i32) -> bool {
        let Some((block, state)) = self.get_block_with_state(pos) else {
            self.clipped += 1;
            return false;
        };
        if block == *self.composite {
            let parts = self.parts_at(pos).unwrap_or_default();
            let turned = parts
                .into_iter()
                .map(|(part, state)| {
                    let state = self
                        .block_asset(&part)
                        .map_or(state, |asset| asset.rotate_around_by(state, axis, turns));
                    (part, state)
                })
                .collect();
            return self.set_composite(pos, turned);
        }
        let Some(asset) = self.block_asset(&block) else {
            return false;
        };
        let turned = asset.rotate_around_by(state, axis, turns);
        self.set_block_with_state(pos, &block, turned)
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
    /// in a chunk that is not loaded, or outside the limit, is clipped.
    pub fn modify(
        &mut self,
        pos: BlockPos,
        choose: impl FnOnce(&Handle<Block>) -> Option<Handle<Block>>,
    ) -> bool {
        self.modify_with_state(pos, |current, _| {
            let block = choose(current)?;
            (block != *current).then_some((block, 0))
        })
    }

    /// Like [`Self::modify`], with access to the current and new block states.
    pub fn modify_with_state(
        &mut self,
        pos: BlockPos,
        choose: impl FnOnce(&Handle<Block>, u16) -> Option<(Handle<Block>, u16)>,
    ) -> bool {
        if self.limit.is_some_and(|limit| !limit.contains(pos)) {
            self.clipped += 1;
            return false;
        }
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
        let (current, current_state) = writer.get_block_with_state(local);
        let current = current.clone();
        let Some((block, state)) = choose(&current, current_state) else {
            return false;
        };
        if (&block, state) == (&current, current_state)
            || self.params.fixed_types.actor(&block).is_some()
        {
            return false;
        }
        writer.set_block_with_state(local, &block, state);
        self.recorder.block(
            pos.chunk_pos(),
            local,
            (&current, current_state),
            (&block, state),
        );
        self.changed += 1;
        true
    }

    /// Sets a block. See [`Self::modify`].
    pub fn set_block(&mut self, pos: BlockPos, block: &Handle<Block>) -> bool {
        self.modify(pos, |_| Some(block.clone()))
    }

    /// Sets a block and its state as an undoable edit.
    pub fn set_block_with_state(
        &mut self,
        pos: BlockPos,
        block: &Handle<Block>,
        state: u16,
    ) -> bool {
        self.modify_with_state(pos, |_, _| Some((block.clone(), state)))
    }

    /// Places a registered fixed actor with its anchor (minimum corner) at
    /// `anchor`. Every cell of its footprint must be air, loaded and inside
    /// the limit. Returns the new actor entity, which spawns when commands
    /// apply.
    pub fn place_fixed_actor(&mut self, anchor: BlockPos, block: &Handle<Block>) -> Option<Entity> {
        self.place_rotated_fixed_actor(anchor, block, FixedActorRotation::None)
    }

    /// Places an actor at the minimum corner of its rotated footprint.
    pub fn place_rotated_fixed_actor(
        &mut self,
        anchor: BlockPos,
        block: &Handle<Block>,
        rotation: FixedActorRotation,
    ) -> Option<Entity> {
        self.place(anchor, block, ActorUuid::default(), rotation)
    }

    fn place(
        &mut self,
        anchor: BlockPos,
        block: &Handle<Block>,
        uuid: ActorUuid,
        rotation: FixedActorRotation,
    ) -> Option<Entity> {
        let size = rotation.size(self.params.fixed_types.size(block)?);
        let record = FixedActorRecord {
            anchor,
            block: block.clone(),
            size,
            uuid,
            rotation,
        };
        let max = BlockPos(*anchor + size.as_ivec3() - IVec3::ONE);
        if record
            .chunks()
            .any(|chunk| self.world.get_chunk(chunk).is_none())
            || self
                .limit
                .is_some_and(|limit| !limit.contains(anchor) || !limit.contains(max))
        {
            self.clipped += 1;
            return None;
        }
        let entity = self
            .params
            .chunks
            .try_place_rotated_fixed_actor(self.world, anchor, block, self.air, uuid, rotation)?;
        self.recorder.actor(ActorChange::Placed(record));
        self.changed += 1;
        Some(entity)
    }

    /// Reorients a fixed actor in place, recording its original orientation
    /// and footprint for undo. The anchor and entity remain the same.
    pub fn rotate_fixed_actor(
        &mut self,
        anchor: BlockPos,
        entity: Entity,
        rotation: FixedActorRotation,
    ) -> bool {
        if self.fixed_actor_at(anchor) != Some(entity) {
            return false;
        }
        let Some(block) = self.get_block(anchor) else {
            return false;
        };
        let Ok((actor, &uuid)) = self.params.actors.get(entity) else {
            return false;
        };
        let before_rotation = actor.rotation();
        let before_size = actor.size();
        let after_size = FixedActorRotation::new(
            i32::from(rotation.turns()) - i32::from(before_rotation.turns()),
        )
        .size(before_size);
        // Check in wide coordinates before converting the footprint back.
        let max = anchor.as_i64vec3() + after_size.as_i64vec3() - I64Vec3::ONE;
        if max.cmpgt(I64Vec3::splat(i64::from(i32::MAX))).any()
            || self.limit.is_some_and(|limit| {
                !limit.contains(anchor) || !limit.contains(BlockPos(max.as_ivec3()))
            })
        {
            return false;
        }
        if !self
            .params
            .chunks
            .try_rotate_fixed_actor(self.world, anchor, (entity, actor), rotation)
        {
            return false;
        }
        let before = FixedActorRecord {
            anchor,
            block,
            size: before_size,
            uuid,
            rotation: before_rotation,
        };
        let after = FixedActorRecord {
            size: after_size,
            rotation,
            ..before.clone()
        };
        self.recorder.actor(ActorChange::Turned { before, after });
        self.changed += 1;
        true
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
        let rotation = fixed.rotation();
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
            rotation,
        };
        let max = BlockPos(*anchor + size.as_ivec3() - IVec3::ONE);
        for cell in BlockBox::from_corners(anchor, max).blocks() {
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
    ///
    /// An edit removes a fixed actor before it writes the actor's cells, and
    /// places one after its cells are clear. Both directions keep that order:
    /// first the actors to take away, then the blocks, then the actors to put
    /// back. The limit does not apply: history is written back as it was.
    pub(crate) fn replay(&mut self, changes: &ChangeSet, undo: bool) {
        self.limit = None;
        let mut take = Vec::new();
        let mut put = Vec::new();
        let mut turn = Vec::new();
        let actors = changes.actor_changes();
        let ordered: Box<dyn Iterator<Item = &ActorChange>> = if undo {
            Box::new(actors.iter().rev())
        } else {
            Box::new(actors.iter())
        };
        for change in ordered {
            match (change, undo) {
                (ActorChange::Placed(record), false) | (ActorChange::Removed(record), true) => {
                    put.push(record)
                }
                (ActorChange::Placed(record), true) | (ActorChange::Removed(record), false) => {
                    take.push(record)
                }
                (ActorChange::Turned { before, after }, undo) => {
                    turn.push(if undo { before } else { after });
                }
            }
        }

        for record in take {
            self.remove_fixed_actor(record.anchor);
        }
        for chunk in changes.chunk_changes() {
            for cell in &chunk.cells {
                let key = if undo { cell.before } else { cell.after };
                let (block, state) = &chunk.palette[key];
                match self.write_raw(cell_pos(chunk.pos, cell.index), block, *state) {
                    Write::Changed => self.changed += 1,
                    Write::Unchanged => {}
                    Write::Clipped => self.clipped += 1,
                }
            }
        }
        for record in turn {
            if let Some(entity) = self.fixed_actor_at(record.anchor)
                && self
                    .params
                    .actors
                    .get(entity)
                    .is_ok_and(|(_, uuid)| *uuid == record.uuid)
            {
                self.rotate_fixed_actor(record.anchor, entity, record.rotation);
            }
        }
        for record in put {
            self.place(record.anchor, &record.block, record.uuid, record.rotation);
        }
    }

    /// Writes a block without recording it. Cells held by a fixed actor are
    /// left alone.
    fn write_raw(&mut self, pos: BlockPos, block: &Handle<Block>, state: u16) -> Write {
        let Some(chunk) = self.world.get_chunk(pos.chunk_pos()) else {
            return Write::Clipped;
        };
        let Ok(mut writer) = self.params.chunks.chunk_mut(chunk) else {
            return Write::Clipped;
        };
        let local = pos.local_pos();
        if writer.get_fixed_actor(local).is_some()
            || writer.get_block_with_state(local) == (block, state)
        {
            return Write::Unchanged;
        }
        writer.set_block_with_state(local, block, state);
        Write::Changed
    }

    pub(crate) fn finish(self) -> (ChangeSet, usize, usize) {
        (self.recorder.finish(), self.changed, self.clipped)
    }
}
