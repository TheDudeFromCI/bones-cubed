//! Editor actions built on the edit crate's extension points: a line
//! [`Shape`] and a flood fill [`Edit`].

use std::collections::{HashSet, VecDeque};

use bevy::prelude::*;
use bones_cubed::block::asset::Block;
use bones_cubed::edit::edit::{Edit, EditContext};
use bones_cubed::edit::gizmos::draw_box;
use bones_cubed::edit::shape::{BlockBox, Shape};
use bones_cubed::edit::writer::EditWriter;
use bones_cubed::world::pos::{BlockPos, ChunkPos};

/// A one block thick straight line between two cells, both included. Each
/// cell touches the next by a face, an edge or a corner.
pub(crate) struct Line {
    bounds: BlockBox,
    cells: HashSet<BlockPos>,
}

impl Line {
    pub(crate) fn new(from: BlockPos, to: BlockPos) -> Self {
        let delta = (*to - *from).as_vec3();
        let steps = delta.abs().max_element() as i32;
        let cells = (0 ..= steps)
            .map(|step| {
                let t = if steps == 0 {
                    0.0
                } else {
                    step as f32 / steps as f32
                };
                BlockPos(*from + (delta * t).round().as_ivec3())
            })
            .collect();
        Self {
            bounds: BlockBox::from_corners(from, to),
            cells,
        }
    }

    /// The number of cells in the line.
    pub(crate) fn len(&self) -> usize {
        self.cells.len()
    }
}

impl Shape for Line {
    fn bounds(&self) -> BlockBox {
        self.bounds
    }

    fn contains(&self, pos: BlockPos) -> bool {
        self.cells.contains(&pos)
    }

    fn draw(&self, gizmos: &mut Gizmos, transform: &GlobalTransform, color: Color) {
        for cell in &self.cells {
            draw_box(gizmos, transform, BlockBox::single(*cell), color);
        }
    }
}

/// Replaces the block at `start`, and every block like it connected to it
/// through faces, with `block`. The fill stays inside `bounds` and the
/// queue's limit, and stops at fixed actors and at chunks that are not
/// loaded.
pub(crate) struct FloodFill {
    pub start: BlockPos,
    pub block: Handle<Block>,
    pub bounds: BlockBox,
    /// The loaded chunks inside `bounds`. Others are not created for the
    /// fill.
    pub chunks: Vec<ChunkPos>,
}

impl Edit for FloodFill {
    fn chunks(&self, _: &EditContext) -> Vec<ChunkPos> {
        self.chunks.clone()
    }

    fn apply(&self, writer: &mut EditWriter) {
        let inside = |pos: BlockPos, writer: &EditWriter| {
            self.bounds.contains(pos) && writer.limit().is_none_or(|limit| limit.contains(pos))
        };
        if !inside(self.start, writer) || writer.fixed_actor_at(self.start).is_some() {
            return;
        }
        let Some(target) = writer.get_block(self.start) else {
            return;
        };
        if target == self.block {
            return;
        }

        let mut queue = VecDeque::from([self.start]);
        let mut seen = HashSet::from([self.start]);
        while let Some(pos) = queue.pop_front() {
            if !writer.set_block(pos, &self.block) {
                continue;
            }
            for dir in [
                IVec3::X,
                IVec3::NEG_X,
                IVec3::Y,
                IVec3::NEG_Y,
                IVec3::Z,
                IVec3::NEG_Z,
            ] {
                let next = BlockPos(*pos + dir);
                if inside(next, writer)
                    && seen.insert(next)
                    && writer.fixed_actor_at(next).is_none()
                    && writer.get_block(next).as_ref() == Some(&target)
                {
                    queue.push_back(next);
                }
            }
        }
    }
}

/// The box a flood fill from `start` may reach: the selection if it holds
/// `start`, otherwise the cells within `radius` of it on each axis.
pub(crate) fn flood_bounds(start: BlockPos, selection: Option<BlockBox>, radius: i32) -> BlockBox {
    selection
        .filter(|selection| selection.contains(start))
        .unwrap_or_else(|| {
            BlockBox::from_corners(
                BlockPos(*start - IVec3::splat(radius)),
                BlockPos(*start + IVec3::splat(radius)),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_join_their_ends_without_gaps() {
        let from = BlockPos::new(0, 0, 0);
        let to = BlockPos::new(6, -3, 2);
        let line = Line::new(from, to);
        assert_eq!(line.len(), 7);
        assert!(line.contains(from) && line.contains(to));
        // Each cell touches the one before it.
        let mut cells: Vec<_> = line.cells.iter().copied().collect();
        cells.sort_by_key(|pos| pos.x);
        for pair in cells.windows(2) {
            let step = (*pair[1] - *pair[0]).abs();
            assert!(step.max_element() == 1, "{pair:?}");
        }
        assert_eq!(Line::new(from, from).len(), 1);
    }

    #[test]
    fn floods_stay_in_the_selection_that_holds_them() {
        let start = BlockPos::new(5, 5, 5);
        let selection = BlockBox::from_corners(BlockPos::new(0, 0, 0), BlockPos::new(9, 9, 9));
        assert_eq!(flood_bounds(start, Some(selection), 4), selection);
        let elsewhere = BlockBox::single(BlockPos::new(20, 0, 0));
        let around = flood_bounds(start, Some(elsewhere), 4);
        assert_eq!(around.min(), BlockPos::new(1, 1, 1));
        assert_eq!(around.max(), BlockPos::new(9, 9, 9));
    }
}
