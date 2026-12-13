use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bones_cubed_actor::ActorUuid;
use bones_cubed_actor::asset::Actor;
use bones_cubed_block::asset::Block;
#[cfg(feature = "render")]
use bones_cubed_block::models::culling::Culling;

#[cfg(feature = "render")]
use crate::chunk::BChunkCulling;
use crate::chunk::{BChunk, Composition};
use crate::fixed_actor::{
    FixedActor,
    FixedActorRotation,
    FixedActorTypes,
    Footprint,
    spawn_fixed_actor,
};
#[cfg(feature = "render")]
use crate::pos::BlockFace;
use crate::pos::{BlockPos, LocalPos};
#[cfg(feature = "render")]
use crate::remesh::RenderedChunk;
use crate::world::BWorld;

/// System parameter for safely accessing chunks and their related data for
/// reading.
#[derive(SystemParam)]
pub struct BChunkReader<'w, 's> {
    blocks: Res<'w, Assets<Block>>,
    fixed_types: Option<Res<'w, FixedActorTypes>>,
    chunks: Query<'w, 's, &'static BChunk>,
    #[cfg(feature = "render")]
    rendering: Query<
        'w,
        's,
        (
            Option<&'static BChunkCulling>,
            Option<&'static RenderedChunk>,
        ),
        With<BChunk>,
    >,
}

impl<'w, 's> BChunkReader<'w, 's> {
    /// Gets the block handle at a world position.
    ///
    /// Returns `None` if the chunk containing the position is not loaded.
    pub fn get_block(&self, world: &BWorld, pos: BlockPos) -> Option<&Handle<Block>> {
        self.get_block_with_state(world, pos)
            .map(|(block, _)| block)
    }

    /// Gets the block handle and state at a loaded world position.
    pub fn get_block_with_state(
        &self,
        world: &BWorld,
        pos: BlockPos,
    ) -> Option<(&Handle<Block>, u16)> {
        let entity = world.get_chunk(pos.chunk_pos())?;
        let chunk = self.chunks.get(entity).ok()?;
        Some(chunk.get_block_with_state(pos.local_pos()))
    }

    /// Gets a reader for the specified chunk entity.
    ///
    /// This will return an error if the chunk entity does not exist in the
    /// world or does not have a [`BChunk`] component.
    pub fn chunk<'a>(
        &'a self,
        chunk_entity: Entity,
    ) -> Result<BChunkReaderInner<'w, 'a>, BChunkReaderError> {
        let Ok(chunk) = self.chunks.get(chunk_entity) else {
            return Err(BChunkReaderError::ChunkNotFound(chunk_entity));
        };

        #[cfg(feature = "render")]
        let (culling, rendered) = self.rendering.get(chunk_entity).unwrap();
        Ok(BChunkReaderInner {
            blocks: &self.blocks,
            fixed_types: self.fixed_types.as_deref(),
            chunk,
            #[cfg(feature = "render")]
            culling,
            #[cfg(feature = "render")]
            rendered,
        })
    }
}

/// A helper struct that provides access to a chunk and its related data for
/// reading from a single chunk safely.
pub struct BChunkReaderInner<'w, 'a> {
    blocks: &'a Res<'w, Assets<Block>>,
    fixed_types: Option<&'a FixedActorTypes>,
    chunk: &'a BChunk,
    #[cfg(feature = "render")]
    culling: Option<&'a BChunkCulling>,
    #[cfg(feature = "render")]
    rendered: Option<&'a RenderedChunk>,
}

impl<'w, 'a> BChunkReaderInner<'w, 'a> {
    /// Checks if the chunk has been marked as dirty and needs to be remeshed.
    ///
    /// If the chunk does not have a [`RenderedChunk`] component, this will
    /// always return `false`.
    #[cfg(feature = "render")]
    pub fn is_dirty(&self) -> bool {
        self.rendered.map_or(false, |r| r.is_dirty)
    }

    /// Checks if the chunk is empty, meaning that all blocks in the chunk are
    /// of a block type with an empty model and no associated fixed actor.
    pub fn is_empty(&self) -> bool {
        self.chunk.unique_block_types().all(|b| {
            self.fixed_types.and_then(|types| types.actor(b)).is_none()
                && self
                    .blocks
                    .get(b)
                    .is_some_and(|block| block.model().is_empty())
        })
    }

    /// Gets the block type at the given position in the chunk.
    pub fn get_block(&self, pos: LocalPos) -> &Handle<Block> {
        self.chunk.get_block(pos)
    }

    /// Gets the block handle and state at a position in the chunk.
    pub fn get_block_with_state(&self, pos: LocalPos) -> (&Handle<Block>, u16) {
        self.chunk.get_block_with_state(pos)
    }

    /// The parts of one of the chunk's compositions.
    pub fn composition(&self, index: u16) -> Option<&[(Handle<Block>, u16)]> {
        self.chunk.composition(index)
    }

    /// Gets the live fixed actor at the given position, if one has spawned.
    pub fn get_fixed_actor(&self, pos: LocalPos) -> Option<Entity> {
        self.chunk.get_fixed_actor(pos)
    }

    /// Gets the culling value at the given position in the chunk, if the chunk
    /// has a [`BChunkCulling`] component.
    #[cfg(feature = "render")]
    pub fn get_culling(&self, pos: LocalPos) -> Option<Culling> {
        self.culling.as_ref().map(|c| c.get_culling(pos))
    }

    /// Checks if the chunk has any block types that are still loading, meaning
    /// that the block type is not present in the `Assets<Block>` resource.
    pub fn is_loading(&self) -> bool {
        self.chunk
            .referenced_block_types()
            .any(|block_type| self.blocks.get(block_type).is_none())
    }
}

/// Error type for operations on a [`BChunkReader`].
#[derive(Debug, thiserror::Error)]
pub enum BChunkReaderError {
    /// The specified chunk entity was not found in the world.
    #[error("chunk entity {0:?} not found")]
    ChunkNotFound(Entity),
}

/// System parameter for safely accessing chunks and their related data for
/// mutating safely.
#[derive(SystemParam)]
pub struct BChunkWriter<'w, 's> {
    blocks: Res<'w, Assets<Block>>,
    fixed_types: Option<Res<'w, FixedActorTypes>>,
    commands: Commands<'w, 's>,
    chunks: Query<'w, 's, &'static mut BChunk>,
    #[cfg(feature = "render")]
    rendering: Query<'w, 's, ChunkRendering, With<BChunk>>,
    #[cfg(feature = "render")]
    parents: Query<'w, 's, &'static ChildOf>,
    #[cfg(feature = "render")]
    worlds: Query<'w, 's, &'static BWorld>,
}

#[cfg(feature = "render")]
type ChunkRendering = (
    Option<&'static mut BChunkCulling>,
    Option<&'static mut RenderedChunk>,
);

impl<'w, 's> BChunkWriter<'w, 's> {
    /// Sets the block at a world position. When the block changes, this updates
    /// culling across chunk borders and marks affected rendered chunks dirty.
    ///
    /// Returns `None` if the chunk containing the position is not loaded and
    /// `Some(())` if the position was accessible, including unchanged blocks.
    ///
    /// Replacing a cell occupied by a fixed actor triggers cleanup of the
    /// entire footprint during fixed actor sync, including in other chunks.
    /// Use [`Self::try_place_block`] to place a multi-cell fixed actor.
    pub fn set_block(
        &mut self,
        world: &BWorld,
        pos: BlockPos,
        block: &Handle<Block>,
    ) -> Option<()> {
        self.set_block_with_state(world, pos, block, 0)
    }

    /// Sets the block handle and state at a loaded world position.
    /// Updates the chunk mesh when either value changes.
    pub fn set_block_with_state(
        &mut self,
        world: &BWorld,
        pos: BlockPos,
        block: &Handle<Block>,
        state: u16,
    ) -> Option<()> {
        let entity = world.get_chunk(pos.chunk_pos())?;
        self.chunk_mut(entity)
            .ok()?
            .set_block_with_state(pos.local_pos(), block, state);
        Some(())
    }

    /// Places a block or a full fixed actor footprint in the given world.
    /// Returns `false` if a required chunk is missing or a cell is occupied.
    /// The position is the minimum corner of the footprint along X, Y and Z.
    pub fn try_place_block(
        &mut self,
        world: &BWorld,
        pos: BlockPos,
        block: &Handle<Block>,
        air: &Handle<Block>,
    ) -> bool {
        let Some(anchor_chunk) = world.get_chunk(pos.chunk_pos()) else {
            return false;
        };
        let Some((actor, size)) = self
            .fixed_types
            .as_deref()
            .and_then(|types| types.multi_cell_actor(block))
        else {
            return self
                .chunk_mut(anchor_chunk)
                .is_ok_and(|mut chunk| chunk.try_place_block(pos.local_pos(), block, air));
        };
        let actor = actor.clone();
        self.place_fixed_actor(
            world,
            pos,
            block,
            air,
            (&actor, size, FixedActorRotation::None),
            ActorUuid::default(),
        )
        .is_some()
    }

    /// Reserves the cells of a registered fixed actor and returns its entity.
    /// The actor is spawned through commands with the supplied persistent ID,
    /// including for one-cell footprints.
    pub fn try_place_fixed_actor(
        &mut self,
        world: &BWorld,
        pos: BlockPos,
        block: &Handle<Block>,
        air: &Handle<Block>,
        uuid: ActorUuid,
    ) -> Option<Entity> {
        self.try_place_rotated_fixed_actor(world, pos, block, air, uuid, FixedActorRotation::None)
    }

    /// Places a fixed actor at the minimum corner of its rotated footprint.
    pub fn try_place_rotated_fixed_actor(
        &mut self,
        world: &BWorld,
        pos: BlockPos,
        block: &Handle<Block>,
        air: &Handle<Block>,
        uuid: ActorUuid,
        rotation: FixedActorRotation,
    ) -> Option<Entity> {
        let types = self.fixed_types.as_deref()?;
        let actor = types.actor(block)?.clone();
        let size = types.size(block)?;
        self.place_fixed_actor(world, pos, block, air, (&actor, size, rotation), uuid)
    }

    fn place_fixed_actor(
        &mut self,
        world: &BWorld,
        pos: BlockPos,
        block: &Handle<Block>,
        air: &Handle<Block>,
        (actor, size, rotation): (&Handle<Actor>, UVec3, FixedActorRotation),
        uuid: ActorUuid,
    ) -> Option<Entity> {
        let anchor_chunk = world.get_chunk(pos.chunk_pos())?;
        if block == air {
            return None;
        }
        let size = rotation.size(size);
        let footprint = Footprint::plan(pos.0, size, air, |cell| {
            let cell = BlockPos::from(cell);
            let entity = world.get_chunk(cell.chunk_pos())?;
            let local = cell.local_pos();
            let chunk = self.chunks.get(entity).ok()?;
            (chunk.get_block(local) == air).then_some((entity, local))
        })?;
        let cells = footprint.cells.clone();
        let entity = spawn_fixed_actor(
            &mut self.commands,
            anchor_chunk,
            pos,
            actor,
            (size, rotation),
            Some(footprint),
            uuid,
        );
        for (chunk, local) in cells {
            self.chunk_mut(chunk)
                .unwrap()
                .occupy_fixed_actor(local, entity, block);
        }
        Some(entity)
    }

    /// Reorients an existing fixed actor at its minimum corner, preserving
    /// its entity and state. Supply the fixed actor component of `entity`.
    /// An expanded footprint must fit in loaded air cells. Returns false if
    /// the actor cannot turn or is already facing that way.
    pub fn try_rotate_fixed_actor(
        &mut self,
        world: &BWorld,
        anchor: BlockPos,
        (entity, actor): (Entity, &FixedActor),
        rotation: FixedActorRotation,
    ) -> bool {
        let Some(anchor_chunk) = world.get_chunk(anchor.chunk_pos()) else {
            return false;
        };
        let Ok(chunk) = self.chunks.get(anchor_chunk) else {
            return false;
        };
        if anchor.local_pos() != actor.pos()
            || chunk.get_fixed_actor(actor.pos()) != Some(entity)
            || actor
                .footprint()
                .and_then(|footprint| footprint.cells.first())
                .is_some_and(|cell| *cell != (anchor_chunk, actor.pos()))
            || actor.rotation() == rotation
        {
            return false;
        }
        let size = FixedActorRotation::new(
            i32::from(rotation.turns()) - i32::from(actor.rotation().turns()),
        )
        .size(actor.size());
        let mut new_footprint = None;
        if size != actor.size() {
            let Some(old) = actor.footprint() else {
                return false;
            };
            let marker = chunk.get_block(actor.pos()).clone();
            let Some(new) = Footprint::plan(anchor.0, size, &old.air, |cell| {
                let pos = BlockPos(cell);
                let entity_at = world.get_chunk(pos.chunk_pos())?;
                let local = pos.local_pos();
                let chunk = self.chunks.get(entity_at).ok()?;
                match chunk.get_fixed_actor(local) {
                    Some(occupant) if occupant == entity => Some((entity_at, local)),
                    None if chunk.get_block(local) == &old.air => Some((entity_at, local)),
                    _ => None,
                }
            }) else {
                return false;
            };
            let old_cells: bevy::platform::collections::HashSet<_> =
                old.cells.iter().copied().collect();
            let new_cells: bevy::platform::collections::HashSet<_> =
                new.cells.iter().copied().collect();
            if old_cells.iter().any(|(chunk, local)| {
                self.chunks
                    .get(*chunk)
                    .ok()
                    .and_then(|chunk| chunk.get_fixed_actor(*local))
                    != Some(entity)
            }) {
                return false;
            }
            for &(chunk, local) in old_cells.difference(&new_cells) {
                self.chunk_mut(chunk)
                    .unwrap()
                    .clear_fixed_actor(local, entity, &new.air);
            }
            for &(chunk, local) in new_cells.difference(&old_cells) {
                self.chunk_mut(chunk)
                    .unwrap()
                    .occupy_fixed_actor(local, entity, &marker);
            }
            new_footprint = Some(new);
        }
        self.commands.queue(move |ecs: &mut World| {
            let mut query = ecs.query::<(&mut FixedActor, &mut Transform)>();
            if let Ok((mut actor, mut transform)) = query.get_mut(ecs, entity) {
                actor.turn(&mut transform, size, rotation, new_footprint);
            }
        });
        true
    }

    /// Gets a writer for the specified chunk entity.
    ///
    /// This will return an error if the chunk entity does not exist in the
    /// world or does not have a [`BChunk`] component.
    pub fn chunk_mut<'a>(
        &'a mut self,
        chunk_entity: Entity,
    ) -> Result<BChunkWriterInner<'w, 'a>, BChunkWriterError> {
        if !self.chunks.contains(chunk_entity) {
            return Err(BChunkWriterError::ChunkNotFound(chunk_entity));
        }

        Ok(BChunkWriterInner {
            blocks: &self.blocks,
            fixed_types: self.fixed_types.as_deref(),
            commands: self.commands.reborrow(),
            chunk_entity,
            chunks: self.chunks.reborrow(),
            #[cfg(feature = "render")]
            rendering: self.rendering.reborrow(),
            #[cfg(feature = "render")]
            world: self
                .parents
                .get(chunk_entity)
                .ok()
                .and_then(|parent| self.worlds.get(parent.parent()).ok()),
        })
    }
}

/// A helper struct that provides access to a chunk and its related data for
/// mutating a single chunk safely.
pub struct BChunkWriterInner<'w, 'a> {
    blocks: &'a Res<'w, Assets<Block>>,
    fixed_types: Option<&'a FixedActorTypes>,
    commands: Commands<'w, 'a>,
    chunk_entity: Entity,
    chunks: Query<'a, 'a, &'static mut BChunk>,
    #[cfg(feature = "render")]
    rendering: Query<'a, 'a, ChunkRendering, With<BChunk>>,
    #[cfg(feature = "render")]
    world: Option<&'a BWorld>,
}

impl<'w, 'a> BChunkWriterInner<'w, 'a> {
    /// Checks if the chunk has been marked as dirty and needs to be remeshed.
    ///
    /// If the chunk does not have a [`RenderedChunk`] component, this will
    /// always return `false`.
    #[cfg(feature = "render")]
    pub fn is_dirty(&self) -> bool {
        self.rendering
            .get(self.chunk_entity)
            .ok()
            .and_then(|(_, rendered)| rendered)
            .is_some_and(|rendered| rendered.is_dirty)
    }

    /// Marks the chunk as dirty or not dirty, indicating whether it needs to be
    /// remeshed.
    ///
    /// If the chunk does not have a [`RenderedChunk`] component, this function
    /// will do nothing.
    #[cfg(feature = "render")]
    pub fn set_dirty(&mut self, dirty: bool) {
        if let Ok((_, Some(mut rendered))) = self.rendering.get_mut(self.chunk_entity) {
            rendered.is_dirty = dirty;
        }
    }

    /// Gets the block at the given position in the chunk.
    pub fn get_block(&self, pos: LocalPos) -> &Handle<Block> {
        self.chunks.get(self.chunk_entity).unwrap().get_block(pos)
    }

    /// Gets the block handle and state at a position in the chunk.
    pub fn get_block_with_state(&self, pos: LocalPos) -> (&Handle<Block>, u16) {
        self.chunks
            .get(self.chunk_entity)
            .unwrap()
            .get_block_with_state(pos)
    }

    /// Gets the live fixed actor at the given position, if one has spawned.
    pub fn get_fixed_actor(&self, pos: LocalPos) -> Option<Entity> {
        self.chunks
            .get(self.chunk_entity)
            .unwrap()
            .get_fixed_actor(pos)
    }

    /// Places a block or a fixed actor if every required cell in this chunk
    /// contains the caller's air block. Use [`BChunkWriter::try_place_block`]
    /// for footprints that can extend across chunk boundaries.
    pub fn try_place_block(
        &mut self,
        pos: LocalPos,
        block: &Handle<Block>,
        air: &Handle<Block>,
    ) -> bool {
        if self.get_block(pos) != air || block == air {
            return false;
        }
        if let Some((actor, size)) = self
            .fixed_types
            .and_then(|types| types.multi_cell_actor(block))
        {
            let Some(footprint) = Footprint::plan(IVec3::from(pos), size, air, |cell| {
                if cell.max_element() >= 16 {
                    return None;
                }
                let cell = LocalPos::from(cell);
                (self.get_block(cell) == air).then_some((self.chunk_entity, cell))
            }) else {
                return false;
            };
            let cells = footprint.cells.clone();
            let anchor = self
                .chunks
                .get(self.chunk_entity)
                .unwrap()
                .pos()
                .block_pos(pos);
            let entity = spawn_fixed_actor(
                &mut self.commands,
                self.chunk_entity,
                anchor,
                actor,
                (size, FixedActorRotation::None),
                Some(footprint),
                ActorUuid::default(),
            );
            for (_, cell) in cells {
                self.occupy_fixed_actor(cell, entity, block);
            }
            return true;
        }
        self.set_block(pos, block);
        true
    }

    fn occupy_fixed_actor(&mut self, pos: LocalPos, actor: Entity, block: &Handle<Block>) {
        self.set_block(pos, block);
        let mut chunk = self.chunks.get_mut(self.chunk_entity).unwrap();
        let fixed_actors = &mut chunk.bypass_change_detection().fixed_actors;
        if fixed_actors.insert(pos, actor) != Some(actor) {
            chunk.set_changed();
        }
    }

    pub(crate) fn clear_fixed_actor(&mut self, pos: LocalPos, actor: Entity, air: &Handle<Block>) {
        if self.get_fixed_actor(pos) == Some(actor) {
            let mut chunk = self.chunks.get_mut(self.chunk_entity).unwrap();
            chunk.bypass_change_detection().fixed_actors.remove(&pos);
            chunk.set_changed();
            self.set_block(pos, air);
        }
    }

    /// Sets the block at the given position with its default state.
    pub fn set_block(&mut self, pos: LocalPos, block: &Handle<Block>) {
        self.set_block_with_state(pos, block, 0);
    }

    /// The parts of one of the chunk's compositions.
    pub fn composition(&self, index: u16) -> Option<&[(Handle<Block>, u16)]> {
        self.chunks
            .get(self.chunk_entity)
            .unwrap()
            .composition(index)
    }

    /// Adds a composition to the chunk's list, or finds an equal one, and
    /// returns the state for a composite block that shows it. See
    /// [`BChunk::add_composition`]. Set a composite block with this state to
    /// show it.
    pub fn add_composition(&mut self, parts: Composition) -> Option<u16> {
        self.chunks
            .get_mut(self.chunk_entity)
            .unwrap()
            .bypass_change_detection()
            .add_composition(parts)
    }

    /// Sets the block handle and state at the given position in the chunk.
    ///
    /// Updates culling for the block and its neighbours, including across
    /// chunk borders in the parent world. Marks affected rendered chunks dirty
    /// when the block handle or state changes.
    ///
    /// If the chunk contains blocks that are still loading, culling information
    /// will be marked as `UNKNOWN`, and calculated during the next chunk
    /// remesh.
    pub fn set_block_with_state(&mut self, pos: LocalPos, block: &Handle<Block>, state: u16) {
        let mut chunk = self.chunks.get_mut(self.chunk_entity).unwrap();
        if !chunk
            .bypass_change_detection()
            .set_block_with_state_unchecked(pos, block, state)
        {
            return;
        }
        chunk.set_changed();
        #[cfg(feature = "render")]
        {
            let chunk_pos = chunk.pos();
            self.update_culling(self.chunk_entity, pos, true);
            for face in BlockFace::ALL {
                let direction = face.direction_vector();
                if let Some(local) = pos.try_add(direction) {
                    self.update_culling(self.chunk_entity, local, false);
                } else if let Some(entity) = self
                    .world
                    .and_then(|world| world.get_neighbour(chunk_pos, face))
                {
                    self.update_culling(entity, (IVec3::from(pos) + direction).into(), true);
                }
            }
        }
    }

    /// Recalculates the culling information for the block at the given position
    /// in the chunk, if the chunk has a [`BChunkCulling`] component.
    ///
    /// If there was a change in the culling value, this will also mark the
    /// chunk as dirty if it has a [`RenderedChunk`] component.
    #[cfg(feature = "render")]
    pub fn recalculate_culling_at(&mut self, pos: LocalPos) {
        self.update_culling(self.chunk_entity, pos, false);
    }

    #[cfg(feature = "render")]
    fn update_culling(&mut self, entity: Entity, pos: LocalPos, force_dirty: bool) {
        let Ok((culling, rendered)) = self.rendering.get_mut(entity) else {
            return;
        };

        let changed = culling.is_some_and(|mut culling| {
            let chunk = self.chunks.get(entity).unwrap();
            culling.recalculate_with_neighbours(
                self.blocks,
                chunk,
                pos,
                |face| {
                    let neighbour = self.world?.get_neighbour(chunk.pos(), face)?;
                    self.chunks.get(neighbour).ok()
                },
                |_| {},
            )
        });
        if let Some(mut rendered) = rendered
            && (force_dirty || changed)
        {
            rendered.is_dirty = true;
        }
    }

    /// Checks if the chunk has any block types that are still loading, meaning
    /// that the block type is not present in the `Assets<Block>` resource.
    pub fn is_loading(&self) -> bool {
        self.chunks
            .get(self.chunk_entity)
            .unwrap()
            .referenced_block_types()
            .any(|block_type| self.blocks.get(block_type).is_none())
    }
}

/// Error type for operations on a [`BChunkWriter`].
#[derive(Debug, thiserror::Error)]
pub enum BChunkWriterError {
    /// The specified chunk entity was not found in the world.
    #[error("chunk entity {0:?} not found")]
    ChunkNotFound(Entity),
}
