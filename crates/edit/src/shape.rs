//! Regions of blocks that edits fill.

use bevy::prelude::*;
use bones_cubed_world::pos::{BlockPos, ChunkPos};

/// An inclusive box of block positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockBox {
    min: IVec3,
    max: IVec3,
}

impl BlockBox {
    /// The box between two corners, both inclusive, in any order. A tool that
    /// drags from one block to another passes both blocks.
    #[must_use]
    pub fn from_corners(a: BlockPos, b: BlockPos) -> Self {
        Self {
            min: a.min(*b),
            max: a.max(*b),
        }
    }

    /// A box holding one block.
    #[must_use]
    pub fn single(pos: BlockPos) -> Self {
        Self::from_corners(pos, pos)
    }

    /// The smallest block position in the box.
    #[must_use]
    pub fn min(&self) -> BlockPos {
        BlockPos(self.min)
    }

    /// The largest block position in the box.
    #[must_use]
    pub fn max(&self) -> BlockPos {
        BlockPos(self.max)
    }

    /// The number of blocks along each axis.
    #[must_use]
    pub fn size(&self) -> UVec3 {
        (self.max - self.min + IVec3::ONE).as_uvec3()
    }

    /// Whether the block is inside the box.
    #[must_use]
    pub fn contains(&self, pos: BlockPos) -> bool {
        pos.cmpge(self.min).all() && pos.cmple(self.max).all()
    }

    /// The part of this box inside a chunk, if any.
    #[must_use]
    pub fn intersect_chunk(&self, chunk: ChunkPos) -> Option<Self> {
        let start = *chunk * 16;
        let min = self.min.max(start);
        let max = self.max.min(start + IVec3::splat(15));
        min.cmple(max).all().then_some(Self { min, max })
    }

    /// Every chunk the box overlaps.
    pub fn chunks(&self) -> impl Iterator<Item = ChunkPos> + use<> {
        let min = *self.min().chunk_pos();
        let max = *self.max().chunk_pos();
        (min.z ..= max.z).flat_map(move |z| {
            (min.y ..= max.y)
                .flat_map(move |y| (min.x ..= max.x).map(move |x| ChunkPos::new(x, y, z)))
        })
    }

    /// Every block in the box, with X changing fastest, then Y, then Z.
    pub fn blocks(&self) -> impl Iterator<Item = BlockPos> + use<> {
        let (min, max) = (self.min, self.max);
        (min.z ..= max.z).flat_map(move |z| {
            (min.y ..= max.y)
                .flat_map(move |y| (min.x ..= max.x).map(move |x| BlockPos::new(x, y, z)))
        })
    }

    /// The center of the box in block space. Block `(0, 0, 0)` spans `0..1` on
    /// each axis.
    #[must_use]
    pub fn center(&self) -> Vec3 {
        (self.min.as_vec3() + self.max.as_vec3() + Vec3::ONE) * 0.5
    }

    /// Half the size of the box in block space.
    #[must_use]
    pub fn half_size(&self) -> Vec3 {
        self.size().as_vec3() * 0.5
    }
}

/// A region of blocks. Implement it to add a primitive.
pub trait Shape: Send + Sync + 'static {
    /// A box holding every block of the shape.
    fn bounds(&self) -> BlockBox;

    /// Whether the block is part of the shape. Only called for blocks inside
    /// [`Self::bounds`].
    fn contains(&self, pos: BlockPos) -> bool;

    /// Draws an outline in the default gizmo group.
    #[cfg(feature = "gizmos")]
    fn draw(&self, gizmos: &mut Gizmos, transform: &GlobalTransform, color: Color) {
        self.draw_outline(gizmos, transform, color);
    }

    /// Draws the outline for any preview group. The default draws the bounds.
    /// `transform` maps block space to world space.
    #[cfg(feature = "gizmos")]
    fn draw_outline(
        &self,
        gizmos: &mut dyn crate::gizmos::Outline,
        transform: &GlobalTransform,
        color: Color,
    ) {
        crate::gizmos::draw_box(gizmos, transform, self.bounds(), color);
    }
}

impl Shape for Box<dyn Shape> {
    fn bounds(&self) -> BlockBox {
        (**self).bounds()
    }

    fn contains(&self, pos: BlockPos) -> bool {
        (**self).contains(pos)
    }

    #[cfg(feature = "gizmos")]
    fn draw(&self, gizmos: &mut Gizmos, transform: &GlobalTransform, color: Color) {
        (**self).draw(gizmos, transform, color);
    }

    #[cfg(feature = "gizmos")]
    fn draw_outline(
        &self,
        gizmos: &mut dyn crate::gizmos::Outline,
        transform: &GlobalTransform,
        color: Color,
    ) {
        (**self).draw_outline(gizmos, transform, color);
    }
}

/// The axis a cylinder or cone is aligned with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Axis {
    X,
    #[default]
    Y,
    Z,
}

impl Axis {
    /// The index of the axis in a vector.
    pub(crate) fn index(self) -> usize {
        match self {
            Self::X => 0,
            Self::Y => 1,
            Self::Z => 2,
        }
    }

    /// The indices of the two other axes.
    pub(crate) fn others(self) -> [usize; 2] {
        match self {
            Self::X => [1, 2],
            Self::Y => [0, 2],
            Self::Z => [0, 1],
        }
    }
}

/// The offset of a block's center from the box center, in units of the box's
/// half size, so the box spans `-1..1` on each axis.
fn normalized(bounds: &BlockBox, pos: BlockPos) -> Vec3 {
    (pos.as_vec3() + Vec3::splat(0.5) - bounds.center()) / bounds.half_size()
}

/// Every block of a box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cuboid(pub BlockBox);

impl Shape for Cuboid {
    fn bounds(&self) -> BlockBox {
        self.0
    }

    fn contains(&self, pos: BlockPos) -> bool {
        self.0.contains(pos)
    }
}

/// The ellipsoid inscribed in a box: a sphere when the box is a cube. A block
/// is inside when its center is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sphere(pub BlockBox);

impl Sphere {
    /// The sphere around `center` reaching `radius` blocks out on each axis,
    /// `2 * radius + 1` blocks across.
    #[must_use]
    pub fn around(center: BlockPos, radius: u32) -> Self {
        let radius = IVec3::splat(radius as i32);
        Self(BlockBox::from_corners(
            BlockPos(*center - radius),
            BlockPos(*center + radius),
        ))
    }
}

impl Shape for Sphere {
    fn bounds(&self) -> BlockBox {
        self.0
    }

    fn contains(&self, pos: BlockPos) -> bool {
        normalized(&self.0, pos).length_squared() <= 1.0
    }

    #[cfg(feature = "gizmos")]
    fn draw_outline(
        &self,
        gizmos: &mut dyn crate::gizmos::Outline,
        transform: &GlobalTransform,
        color: Color,
    ) {
        crate::gizmos::draw_sphere(gizmos, transform, self.0, color);
    }
}

/// The elliptic cylinder inscribed in a box, along an axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cylinder {
    pub bounds: BlockBox,
    pub axis: Axis,
}

impl Shape for Cylinder {
    fn bounds(&self) -> BlockBox {
        self.bounds
    }

    fn contains(&self, pos: BlockPos) -> bool {
        let offset = normalized(&self.bounds, pos);
        let [a, b] = self.axis.others();
        offset[a] * offset[a] + offset[b] * offset[b] <= 1.0
    }

    #[cfg(feature = "gizmos")]
    fn draw_outline(
        &self,
        gizmos: &mut dyn crate::gizmos::Outline,
        transform: &GlobalTransform,
        color: Color,
    ) {
        crate::gizmos::draw_cylinder(gizmos, transform, self.bounds, self.axis, [1.0, 1.0], color);
    }
}

/// The elliptic cone inscribed in a box, along an axis. Its base fills one end
/// of the box and its tip is at the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cone {
    pub bounds: BlockBox,
    pub axis: Axis,
    /// Whether the tip is at the positive end of the axis (the top, for
    /// [`Axis::Y`]).
    pub tip_positive: bool,
}

impl Shape for Cone {
    fn bounds(&self) -> BlockBox {
        self.bounds
    }

    fn contains(&self, pos: BlockPos) -> bool {
        let offset = normalized(&self.bounds, pos);
        let along = offset[self.axis.index()];
        // 0 at the base, 1 at the tip.
        let height = if self.tip_positive { along } else { -along } * 0.5 + 0.5;
        let radius = 1.0 - height;
        let [a, b] = self.axis.others();
        offset[a] * offset[a] + offset[b] * offset[b] <= radius * radius
    }

    #[cfg(feature = "gizmos")]
    fn draw_outline(
        &self,
        gizmos: &mut dyn crate::gizmos::Outline,
        transform: &GlobalTransform,
        color: Color,
    ) {
        let ends = if self.tip_positive {
            [1.0, 0.0]
        } else {
            [0.0, 1.0]
        };
        crate::gizmos::draw_cylinder(gizmos, transform, self.bounds, self.axis, ends, color);
    }
}

/// Keeps the blocks of a shape within `thickness` blocks of its surface, in
/// any of the six directions. A hollow sphere is a shell.
pub struct Hollow<S> {
    pub shape: S,
    pub thickness: u32,
}

impl<S: Shape> Shape for Hollow<S> {
    fn bounds(&self) -> BlockBox {
        self.shape.bounds()
    }

    fn contains(&self, pos: BlockPos) -> bool {
        near_outside(
            &self.shape,
            pos,
            self.thickness,
            &[
                IVec3::X,
                IVec3::NEG_X,
                IVec3::Y,
                IVec3::NEG_Y,
                IVec3::Z,
                IVec3::NEG_Z,
            ],
        )
    }

    #[cfg(feature = "gizmos")]
    fn draw(&self, gizmos: &mut Gizmos, transform: &GlobalTransform, color: Color) {
        self.shape.draw(gizmos, transform, color);
    }

    #[cfg(feature = "gizmos")]
    fn draw_outline(
        &self,
        gizmos: &mut dyn crate::gizmos::Outline,
        transform: &GlobalTransform,
        color: Color,
    ) {
        self.shape.draw_outline(gizmos, transform, color);
    }
}

/// Keeps the blocks of a shape within `thickness` blocks of its sides along X
/// and Z, leaving the top and bottom open. The walls of a cuboid are a room
/// without floor or ceiling; the walls of a cylinder are a tube.
pub struct Walls<S> {
    pub shape: S,
    pub thickness: u32,
}

impl<S: Shape> Shape for Walls<S> {
    fn bounds(&self) -> BlockBox {
        self.shape.bounds()
    }

    fn contains(&self, pos: BlockPos) -> bool {
        near_outside(
            &self.shape,
            pos,
            self.thickness,
            &[IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z],
        )
    }

    #[cfg(feature = "gizmos")]
    fn draw(&self, gizmos: &mut Gizmos, transform: &GlobalTransform, color: Color) {
        self.shape.draw(gizmos, transform, color);
    }

    #[cfg(feature = "gizmos")]
    fn draw_outline(
        &self,
        gizmos: &mut dyn crate::gizmos::Outline,
        transform: &GlobalTransform,
        color: Color,
    ) {
        self.shape.draw_outline(gizmos, transform, color);
    }
}

/// Whether the block is in the shape and a block within `thickness` steps in
/// one of the directions is not.
fn near_outside(shape: &impl Shape, pos: BlockPos, thickness: u32, directions: &[IVec3]) -> bool {
    if !shape.contains(pos) {
        return false;
    }
    let bounds = shape.bounds();
    directions.iter().any(|&direction| {
        (1 ..= thickness as i32).any(|step| {
            let next = BlockPos(*pos + direction * step);
            !bounds.contains(next) || !shape.contains(next)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(shape: &impl Shape) -> usize {
        shape
            .bounds()
            .blocks()
            .filter(|pos| shape.contains(*pos))
            .count()
    }

    fn cube(size: i32) -> BlockBox {
        BlockBox::from_corners(
            BlockPos::new(0, 0, 0),
            BlockPos::new(size - 1, size - 1, size - 1),
        )
    }

    #[test]
    fn boxes_are_inclusive_and_sorted() {
        let bounds = BlockBox::from_corners(BlockPos::new(3, -1, 5), BlockPos::new(1, 2, 5));
        assert_eq!(bounds.min(), BlockPos::new(1, -1, 5));
        assert_eq!(bounds.size(), UVec3::new(3, 4, 1));
        assert_eq!(bounds.blocks().count(), 12);
        assert_eq!(count(&Cuboid(bounds)), 12);
    }

    #[test]
    fn boxes_split_into_chunks() {
        let bounds = BlockBox::from_corners(BlockPos::new(-1, 0, 15), BlockPos::new(16, 0, 16));
        let chunks: Vec<_> = bounds.chunks().collect();
        assert_eq!(chunks.len(), 3 * 2);
        let total: usize = chunks
            .iter()
            .filter_map(|chunk| bounds.intersect_chunk(*chunk))
            .map(|part| part.blocks().count())
            .sum();
        assert_eq!(total, bounds.blocks().count());
        assert_eq!(bounds.intersect_chunk(ChunkPos::new(0, 1, 0)), None);
    }

    #[test]
    fn spheres_fill_their_box_symmetrically() {
        assert_eq!(count(&Sphere(BlockBox::single(BlockPos::new(4, 4, 4)))), 1);
        let sphere = Sphere::around(BlockPos::new(0, 0, 0), 3);
        assert_eq!(sphere.bounds().size(), UVec3::splat(7));
        // The axis tips and the center are in; the box corners are not.
        for pos in [
            BlockPos::new(0, 0, 0),
            BlockPos::new(3, 0, 0),
            BlockPos::new(0, -3, 0),
            BlockPos::new(0, 0, 3),
        ] {
            assert!(sphere.contains(pos), "{pos:?}");
        }
        assert!(!sphere.contains(BlockPos::new(3, 3, 3)));
        let filled = count(&sphere);
        // Close to the volume of a sphere of radius 3.5.
        let volume = 4.0 / 3.0 * std::f32::consts::PI * 3.5f32.powi(3);
        assert!((filled as f32 - volume).abs() / volume < 0.1, "{filled}");
        for pos in sphere.bounds().blocks() {
            assert_eq!(sphere.contains(pos), sphere.contains(BlockPos(-*pos)));
        }
    }

    #[test]
    fn cylinders_and_cones_follow_their_axis() {
        let bounds = cube(8);
        let cylinder = Cylinder {
            bounds,
            axis: Axis::Y,
        };
        // Every layer of a cylinder is the same.
        let layer = |shape: &dyn Fn(BlockPos) -> bool, y| {
            (0 .. 8)
                .flat_map(|z| (0 .. 8).map(move |x| BlockPos::new(x, y, z)))
                .filter(|pos| shape(*pos))
                .count()
        };
        let cylinder_layer = |y| layer(&|pos| cylinder.contains(pos), y);
        assert!((0 .. 8).all(|y| cylinder_layer(y) == cylinder_layer(0)));
        assert!(cylinder.contains(BlockPos::new(0, 3, 3)));
        assert!(!cylinder.contains(BlockPos::new(0, 3, 0)));

        let cone = Cone {
            bounds,
            axis: Axis::Y,
            tip_positive: true,
        };
        let cone_layer = |y| layer(&|pos| cone.contains(pos), y);
        let layers: Vec<_> = (0 .. 8).map(cone_layer).collect();
        assert!(
            layers.windows(2).all(|pair| pair[0] >= pair[1]),
            "{layers:?}"
        );
        assert!(layers[0] > layers[7]);
        assert!(layers[0] <= cylinder_layer(0));

        let upside_down = Cone {
            tip_positive: false,
            ..cone
        };
        let flipped: Vec<_> = (0 .. 8)
            .map(|y| layer(&|pos| upside_down.contains(pos), y))
            .rev()
            .collect();
        assert_eq!(flipped, layers);

        let sideways = Cylinder {
            bounds,
            axis: Axis::X,
        };
        assert!(sideways.contains(BlockPos::new(0, 3, 3)));
        assert!(!sideways.contains(BlockPos::new(3, 0, 0)));
    }

    #[test]
    fn hollow_and_walls_modify_any_shape() {
        let bounds = cube(6);
        let hollow = Hollow {
            shape: Cuboid(bounds),
            thickness: 1,
        };
        assert_eq!(count(&hollow), 6 * 6 * 6 - 4 * 4 * 4);
        let thick = Hollow {
            shape: Cuboid(bounds),
            thickness: 2,
        };
        assert_eq!(count(&thick), 6 * 6 * 6 - 2 * 2 * 2);
        let walls = Walls {
            shape: Cuboid(bounds),
            thickness: 1,
        };
        assert_eq!(count(&walls), (6 * 6 - 4 * 4) * 6);
        assert!(!walls.contains(BlockPos::new(2, 0, 2)));

        let shell = Hollow {
            shape: Sphere(cube(9)),
            thickness: 1,
        };
        assert!(!shell.contains(BlockPos::new(4, 4, 4)));
        assert!(shell.contains(BlockPos::new(0, 4, 4)));
        assert!(count(&shell) < count(&Sphere(cube(9))));

        let tube = Walls {
            shape: Cylinder {
                bounds: cube(8),
                axis: Axis::Y,
            },
            thickness: 1,
        };
        assert!(tube.contains(BlockPos::new(0, 0, 3)));
        assert!(!tube.contains(BlockPos::new(3, 0, 3)));
    }
}
