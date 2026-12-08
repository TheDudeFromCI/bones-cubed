//! Edits: one change to a world, applied once its chunks are ready.

use bevy::prelude::*;
use bones_cubed_block::asset::Block;
use bones_cubed_block::rotation::RotationAxis;
use bones_cubed_world::fixed_actor::{FixedActorRotation, FixedActorTypes};
use bones_cubed_world::pos::{BlockPos, ChunkPos};

use crate::filter::{Filter, SingleBlock};
use crate::shape::{BlockBox, Cuboid, Shape};
use crate::writer::EditWriter;

/// What an edit can read while it works out its chunks.
pub struct EditContext<'a> {
    pub fixed_types: &'a FixedActorTypes,
}

/// One change to a world. One edit is one undo entry, whatever its size.
///
/// Queue edits with [`EditQueue::push`](crate::queue::EditQueue::push).
/// Implement this trait to add an action.
pub trait Edit: Send + Sync + 'static {
    /// Every chunk the edit may change. The queue loads or creates them
    /// before [`Self::apply`] runs. Chunks that cannot be loaded or created
    /// are clipped: writes to them are skipped.
    fn chunks(&self, context: &EditContext) -> Vec<ChunkPos>;

    /// Makes the change. Every write goes through the writer, which records
    /// it for undo.
    fn apply(&self, writer: &mut EditWriter);
}

/// Fills a region: for each block of the shape, the filter picks the new
/// block. This is the core edit; tools are built from shapes and filters.
pub struct RegionModify {
    shape: Box<dyn Shape>,
    filter: Box<dyn Filter>,
}

impl RegionModify {
    pub fn new(shape: impl Shape, filter: impl Filter) -> Self {
        Self {
            shape: Box::new(shape),
            filter: Box::new(filter),
        }
    }

    /// Sets one block.
    pub fn single(pos: BlockPos, block: Handle<Block>) -> Self {
        Self::new(Cuboid(BlockBox::single(pos)), SingleBlock(block))
    }

    /// The shape this edit fills.
    pub fn shape(&self) -> &dyn Shape {
        &*self.shape
    }
}

impl Edit for RegionModify {
    fn chunks(&self, _: &EditContext) -> Vec<ChunkPos> {
        let bounds = self.shape.bounds();
        bounds
            .chunks()
            .filter(|chunk| {
                bounds
                    .intersect_chunk(*chunk)
                    .is_some_and(|part| part.blocks().any(|pos| self.shape.contains(pos)))
            })
            .collect()
    }

    fn apply(&self, writer: &mut EditWriter) {
        let bounds = self.shape.bounds();
        // Chunk by chunk, so each chunk's writes happen together.
        for chunk in bounds.chunks() {
            let Some(part) = bounds.intersect_chunk(chunk) else {
                continue;
            };
            for pos in part.blocks() {
                if self.shape.contains(pos) {
                    writer.modify(pos, |current| self.filter.block(pos, current));
                }
            }
        }
    }
}

/// Places a registered fixed actor with its anchor (minimum corner) at
/// `anchor`. Nothing happens if a cell of its footprint is not air.
pub struct PlaceFixedActor {
    pub anchor: BlockPos,
    /// The actor's marker block from [`FixedActorTypes`].
    pub block: Handle<Block>,
}

impl PlaceFixedActor {
    /// Creates an edit that places the actor with the given orientation.
    pub fn with_rotation(self, rotation: FixedActorRotation) -> impl Edit {
        RotatedFixedActor(self, rotation)
    }

    fn footprint_chunks(
        &self,
        context: &EditContext,
        rotation: FixedActorRotation,
    ) -> Vec<ChunkPos> {
        let size = rotation.size(context.fixed_types.size(&self.block).unwrap_or(UVec3::ONE));
        let max = BlockPos(*self.anchor + size.as_ivec3() - IVec3::ONE);
        BlockBox::from_corners(self.anchor, max).chunks().collect()
    }
}

impl Edit for PlaceFixedActor {
    fn chunks(&self, context: &EditContext) -> Vec<ChunkPos> {
        self.footprint_chunks(context, FixedActorRotation::None)
    }

    fn apply(&self, writer: &mut EditWriter) {
        writer.place_fixed_actor(self.anchor, &self.block);
    }
}

struct RotatedFixedActor(PlaceFixedActor, FixedActorRotation);

impl Edit for RotatedFixedActor {
    fn chunks(&self, context: &EditContext) -> Vec<ChunkPos> {
        self.0.footprint_chunks(context, self.1)
    }

    fn apply(&self, writer: &mut EditWriter) {
        writer.place_rotated_fixed_actor(self.0.anchor, &self.0.block, self.1);
    }
}

/// Removes the fixed actor occupying a cell, and deletes it from the world
/// file. Its footprint becomes the blocks it replaced.
pub struct RemoveFixedActor(pub BlockPos);

impl Edit for RemoveFixedActor {
    fn chunks(&self, _: &EditContext) -> Vec<ChunkPos> {
        vec![self.0.chunk_pos()]
    }

    fn apply(&self, writer: &mut EditWriter) {
        writer.remove_fixed_actor(self.0);
    }
}

/// Sets one block with a state, such as an orientation or shape properties.
pub struct SetBlock {
    pub pos: BlockPos,
    pub block: Handle<Block>,
    pub state: u16,
}

impl Edit for SetBlock {
    fn chunks(&self, _: &EditContext) -> Vec<ChunkPos> {
        vec![self.pos.chunk_pos()]
    }

    fn apply(&self, writer: &mut EditWriter) {
        writer.set_block_with_state(self.pos, &self.block, self.state);
    }
}

/// Adds a block to a cell, keeping what is already there: the cell becomes
/// a composite block of its old blocks and the new one. Adding to air just
/// places the block. See [`EditWriter::set_composite`].
pub struct AddToComposite {
    pub pos: BlockPos,
    pub block: Handle<Block>,
    pub state: u16,
}

impl Edit for AddToComposite {
    fn chunks(&self, _: &EditContext) -> Vec<ChunkPos> {
        vec![self.pos.chunk_pos()]
    }

    fn apply(&self, writer: &mut EditWriter) {
        let Some(mut parts) = writer.parts_at(self.pos) else {
            return;
        };
        parts.push((self.block.clone(), self.state));
        writer.set_composite(self.pos, parts);
    }
}

/// Turns the block in a cell 90 degrees around a chunk axis. A composite
/// block turns all its parts. See [`EditWriter::rotate`].
pub struct RotateBlock {
    pub pos: BlockPos,
    pub axis: RotationAxis,
}

impl Edit for RotateBlock {
    fn chunks(&self, _: &EditContext) -> Vec<ChunkPos> {
        vec![self.pos.chunk_pos()]
    }

    fn apply(&self, writer: &mut EditWriter) {
        writer.rotate(self.pos, self.axis);
    }
}
