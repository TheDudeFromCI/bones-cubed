//! Pasting a schematic into a world as one undoable edit.

use std::collections::HashSet;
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
/// Then the schematic's fixed actors are placed, each with its rotation and
/// the base size and marker block it is registered with in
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

    /// The cells whose marker keeps the world's cell, from the schematic's
    /// minimum corner. The paste leaves these alone.
    ///
    /// `world` is called for each marked cell, and describes the world's
    /// cell at that world position:
    /// `Some(CellState { solid, air })`, or `None` if its chunk is not loaded,
    /// which is never kept. Use [`CellState::FIXED_ACTOR`] for a cell held by
    /// a fixed actor.
    pub fn kept_cells(&self, mut world: impl FnMut(BlockPos) -> Option<CellState>) -> Vec<UVec3> {
        self.schematic
            .cells()
            .filter_map(|(pos, _, marker)| {
                let marker = marker?;
                let state = world(BlockPos(*self.origin + pos.as_ivec3()))?;
                marker.keeps(state.solid, state.air).then_some(pos)
            })
            .collect()
    }
}

/// What a marker sees of a world's cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellState {
    /// The block is solid (`Block::is_solid`). A block that is not loaded
    /// counts as not solid.
    pub solid: bool,
    /// The block is the paste queue's air block.
    pub air: bool,
}

impl CellState {
    /// A cell held by a fixed actor: neither solid nor air.
    pub const FIXED_ACTOR: Self = Self {
        solid: false,
        air: false,
    };
}

impl Edit for PasteSchematic {
    fn chunks(&self, context: &EditContext) -> Vec<ChunkPos> {
        let mut chunks: Vec<ChunkPos> = self.bounds().chunks().collect();
        for actor in self.schematic.actors() {
            let size = context
                .fixed_types
                .marker(&actor.actor)
                .and_then(|block| context.fixed_types.size(block))
                .map_or(actor.size, |size| actor.rotation.size(size));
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
        let kept: HashSet<UVec3> = self
            .kept_cells(|pos| cell_state(writer, pos))
            .into_iter()
            .collect();
        let mut writes = Vec::new();
        for (pos, block, state, _) in schematic.cells_with_states() {
            if !kept.contains(&pos) {
                writes.push((BlockPos(*self.origin + pos.as_ivec3()), block, state));
            }
        }
        for &(pos, ..) in &writes {
            writer.remove_fixed_actor(pos);
        }
        for (pos, block, state) in writes {
            if block == writer.composite() {
                let parts = schematic.composition(state).unwrap_or_default().to_vec();
                writer.set_composite(pos, parts);
            } else {
                writer.set_block_with_state(pos, block, state);
            }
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
            writer.place_rotated_fixed_actor(anchor, &block, actor.rotation);
        }
    }
}

/// What a marker sees of a world's cell, or `None` if its chunk is not
/// loaded. Writing to such a cell is clipped.
fn cell_state(writer: &mut EditWriter, pos: BlockPos) -> Option<CellState> {
    if writer.fixed_actor_at(pos).is_some() {
        return Some(CellState::FIXED_ACTOR);
    }
    let block = writer.get_block(pos)?;
    Some(CellState {
        air: &block == writer.air(),
        solid: writer
            .block_asset(&block)
            .is_some_and(|block| block.is_solid()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::marker::SchematicMarker;

    #[test]
    fn kept_cells_follow_markers_and_skip_unloaded_cells() {
        let mut schematic = Schematic::new(UVec3::new(4, 1, 1), Handle::default());
        schematic.set_marker(UVec3::new(0, 0, 0), Some(SchematicMarker::AnySolid));
        schematic.set_marker(UVec3::new(1, 0, 0), Some(SchematicMarker::AnySolid));
        schematic.set_marker(UVec3::new(2, 0, 0), Some(SchematicMarker::Any));
        let paste = PasteSchematic {
            schematic: Arc::new(schematic),
            origin: BlockPos::new(10, 0, 0),
        };
        let mut asked = Vec::new();
        let kept = paste.kept_cells(|pos| {
            asked.push(pos.x);
            match pos.x {
                10 => Some(CellState {
                    solid: true,
                    air: false,
                }),
                11 => Some(CellState::FIXED_ACTOR),
                _ => None,
            }
        });
        // Cell 3 has no marker, so the world is not asked about it.
        assert_eq!(asked, [10, 11, 12]);
        assert_eq!(kept, [UVec3::new(0, 0, 0)]);
    }
}
