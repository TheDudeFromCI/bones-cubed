//! Pasting a schematic into a world as one undoable edit.

use std::sync::Arc;

use bevy::prelude::*;
use bones_cubed_edit::edit::{Edit, EditContext};
use bones_cubed_edit::shape::BlockBox;
use bones_cubed_edit::writer::EditWriter;
use bones_cubed_world::pos::{BlockPos, ChunkPos};

use crate::schematic::Schematic;

/// Pastes a schematic with its minimum corner at `origin`. Queue it with
/// [`EditQueue::push`](bones_cubed_edit::queue::EditQueue::push); undo
/// restores everything it changed.
///
/// For each cell:
///
/// 1. If the cell has a [`SchematicMarker`](crate::marker::SchematicMarker) and
///    the world's cell matches it, the world's cell stays. A cell held by a
///    fixed actor counts as neither solid nor air. Markers are checked against
///    the world as it was before the paste.
/// 2. Otherwise a fixed actor holding the cell is removed, and the schematic's
///    block is written. Removing an actor clears its whole footprint, cells
///    kept by a marker included.
///
/// Then the schematic's fixed actors are placed, each with the size and
/// marker block it is registered with in
/// [`FixedActorTypes`](bones_cubed_world::fixed_actor::FixedActorTypes).
/// An actor that is not registered is skipped with a warning, and one whose
/// footprint is not all air is skipped.
pub struct PasteSchematic {
    pub schematic: Arc<Schematic>,
    pub origin: BlockPos,
}

impl PasteSchematic {
    /// The world cells the schematic's box covers.
    pub fn bounds(&self) -> BlockBox {
        let max = *self.origin + self.schematic.size().as_ivec3() - IVec3::ONE;
        BlockBox::from_corners(self.origin, BlockPos(max))
    }
}

impl Edit for PasteSchematic {
    fn chunks(&self, context: &EditContext) -> Vec<ChunkPos> {
        let mut chunks: Vec<ChunkPos> = self.bounds().chunks().collect();
        for actor in self.schematic.actors() {
            let size = context
                .fixed_types
                .marker(&actor.actor)
                .and_then(|block| context.fixed_types.size(block))
                .unwrap_or(actor.size);
            let min = BlockPos(*self.origin + actor.anchor.as_ivec3());
            let max = BlockPos(*min + size.as_ivec3() - IVec3::ONE);
            chunks.extend(BlockBox::from_corners(min, max).chunks());
        }
        chunks.sort_by_key(|chunk| chunk.to_array());
        chunks.dedup();
        chunks
    }

    fn apply(&self, writer: &mut EditWriter) {
        let schematic = &self.schematic;
        let mut writes = Vec::new();
        for (pos, block, marker) in schematic.cells() {
            let world_pos = BlockPos(*self.origin + pos.as_ivec3());
            if let Some(marker) = marker
                && keeps(writer, world_pos, |solid, air| marker.keeps(solid, air))
            {
                continue;
            }
            writes.push((world_pos, block));
        }
        for &(pos, _) in &writes {
            writer.remove_fixed_actor(pos);
        }
        for (pos, block) in writes {
            writer.set_block(pos, block);
        }

        for actor in schematic.actors() {
            let Some(block) = writer.fixed_types().marker(&actor.actor).cloned() else {
                warn!(
                    "Cannot paste fixed actor {:?}: it is not registered in FixedActorTypes",
                    actor.actor
                );
                continue;
            };
            let anchor = BlockPos(*self.origin + actor.anchor.as_ivec3());
            writer.place_fixed_actor(anchor, &block);
        }
    }
}

/// Whether a marker keeps the world's cell. A cell in a chunk that is not
/// loaded is not kept; writing to it is clipped.
fn keeps(writer: &mut EditWriter, pos: BlockPos, rule: impl Fn(bool, bool) -> bool) -> bool {
    if writer.fixed_actor_at(pos).is_some() {
        return rule(false, false);
    }
    let Some(block) = writer.get_block(pos) else {
        return false;
    };
    let air = &block == writer.air();
    let solid = writer
        .block_asset(&block)
        .is_some_and(|block| block.is_solid());
    rule(solid, air)
}
