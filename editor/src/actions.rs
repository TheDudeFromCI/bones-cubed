//! Editor actions built on the edit crate's extension points: a line
//! [`Shape`] and a flood fill [`Edit`].

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use bevy::prelude::*;
use bones_cubed::block::asset::Block;
use bones_cubed::edit::edit::{Edit, EditContext};
use bones_cubed::edit::gizmos::{Outline, draw_box};
use bones_cubed::edit::shape::{BlockBox, Shape};
use bones_cubed::edit::writer::EditWriter;
use bones_cubed::world::pos::{BlockPos, ChunkPos};

/// The thickest line [`Line::new`] draws.
pub(crate) const MAX_LINE_THICKNESS: u32 = 16;

/// A straight line between two cells, both included.
///
/// One block thick, each cell touches the next by a face, an edge or a
/// corner. A thicker line holds every cell whose center is within half the
/// thickness of the line through the ends' centers, so it is round across.
/// For an even thickness, that line is moved half a block across itself,
/// toward +X, +Y and +Z, so that it runs between cells and the line is as many
/// blocks across as its thickness. The ends are rounded, so lines that share an
/// end join smoothly.
#[derive(Clone)]
pub(crate) struct Line {
    bounds: BlockBox,
    cells: Arc<HashSet<BlockPos>>,
}

impl Line {
    /// A line `thickness` blocks thick, from 1 to [`MAX_LINE_THICKNESS`].
    pub(crate) fn new(from: BlockPos, to: BlockPos, thickness: u32) -> Self {
        let thickness = thickness.clamp(1, MAX_LINE_THICKNESS);
        let delta = (*to - *from).as_vec3();
        let steps = delta.abs().max_element() as i32;
        let spine: Vec<BlockPos> = (0 ..= steps)
            .map(|step| {
                let t = if steps == 0 {
                    0.0
                } else {
                    step as f32 / steps as f32
                };
                BlockPos(*from + (delta * t).round().as_ivec3())
            })
            .collect();
        let mut cells: HashSet<BlockPos> = spine.iter().copied().collect();

        if thickness > 1 {
            // Across the line only, so that its ends stay where they are.
            let half = Vec3::splat(0.5);
            let shift = if thickness % 2 == 1 {
                Vec3::ZERO
            } else if delta == Vec3::ZERO {
                half
            } else {
                half.reject_from(delta)
            };
            let a = from.as_vec3() + shift;
            let b = to.as_vec3() + shift;
            let radius = thickness as f32 / 2.0;
            let reach = thickness as i32 / 2 + 1;
            let around = BlockBox::from_corners(
                BlockPos(IVec3::splat(-reach)),
                BlockPos(IVec3::splat(reach)),
            );
            for cell in &spine {
                for offset in around.blocks() {
                    let pos = BlockPos(**cell + *offset);
                    if !cells.contains(&pos) && distance_to_segment(pos.as_vec3(), a, b) <= radius {
                        cells.insert(pos);
                    }
                }
            }
        }

        let mut bounds = BlockBox::from_corners(from, to);
        for cell in &cells {
            bounds = BlockBox::from_corners(
                BlockPos(bounds.min().min(**cell)),
                BlockPos(bounds.max().max(**cell)),
            );
        }
        Self {
            bounds,
            cells: Arc::new(cells),
        }
    }

    /// The number of cells in the line.
    pub(crate) fn len(&self) -> usize {
        self.cells.len()
    }
}

/// The distance from `point` to the segment from `a` to `b`.
fn distance_to_segment(point: Vec3, a: Vec3, b: Vec3) -> f32 {
    let along = b - a;
    let t = if along == Vec3::ZERO {
        0.0
    } else {
        ((point - a).dot(along) / along.length_squared()).clamp(0.0, 1.0)
    };
    point.distance(a + along * t)
}

impl Shape for Line {
    fn bounds(&self) -> BlockBox {
        self.bounds
    }

    fn contains(&self, pos: BlockPos) -> bool {
        self.cells.contains(&pos)
    }

    /// Outlines the cells on the line's surface.
    fn draw_outline(&self, gizmos: &mut dyn Outline, transform: &GlobalTransform, color: Color) {
        let faces = [
            IVec3::X,
            IVec3::NEG_X,
            IVec3::Y,
            IVec3::NEG_Y,
            IVec3::Z,
            IVec3::NEG_Z,
        ];
        for cell in self.cells.iter() {
            let inside = faces
                .iter()
                .all(|face| self.cells.contains(&BlockPos(**cell + *face)));
            if !inside {
                draw_box(gizmos, transform, BlockBox::single(*cell), color);
            }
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
        let line = Line::new(from, to, 1);
        assert_eq!(line.len(), 7);
        assert!(line.contains(from) && line.contains(to));
        // Each cell touches the one before it.
        let mut cells: Vec<_> = line.cells.iter().copied().collect();
        cells.sort_by_key(|pos| pos.x);
        for pair in cells.windows(2) {
            let step = (*pair[1] - *pair[0]).abs();
            assert!(step.max_element() == 1, "{pair:?}");
        }
        assert_eq!(Line::new(from, from, 1).len(), 1);
    }

    #[test]
    fn thick_lines_are_as_wide_as_their_thickness() {
        let from = BlockPos::new(0, 0, 0);
        let to = BlockPos::new(9, 0, 0);
        // Across the line: a 2×2 square, then a 3×3 one, then a 4×4 one
        // without its corners.
        let across = |thickness| {
            let line = Line::new(from, to, thickness);
            line.cells.iter().filter(|cell| cell.x == 5).count()
        };
        assert_eq!(across(1), 1);
        assert_eq!(across(2), 4);
        assert_eq!(across(3), 9);
        assert_eq!(across(4), 12);
        let line = Line::new(from, to, 2);
        assert!(line.contains(BlockPos::new(5, 1, 1)));
        assert!(!line.contains(BlockPos::new(5, -1, 0)));
        assert_eq!(line.bounds().max(), BlockPos::new(9, 1, 1));
        // A one cell line two thick is a 2×2×2 cube.
        assert_eq!(Line::new(from, from, 2).len(), 8);
        // Thicker than the most is the most.
        assert_eq!(
            Line::new(from, to, 100).len(),
            Line::new(from, to, MAX_LINE_THICKNESS).len()
        );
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
