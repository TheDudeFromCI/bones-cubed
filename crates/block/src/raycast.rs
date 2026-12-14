//! Ray intersection against the solid volume of a single block cell.
//!
//! Every test here works in cell space: the cell spans `(0, 0, 0)` to
//! `(1, 1, 1)`, and the ray's direction does not need to be normalized.
//! Distances are in multiples of the direction's length, so a unit direction
//! gives distances in blocks.

use bevy::math::{IVec3, Mat3, Vec3};

use crate::asset::Block;
use crate::models::BlockModel;
use crate::shape::{Cuboid, ShapeProperties, Solid};

/// Where a ray enters a block's solid volume.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellRayHit {
    /// The distance along the ray, in multiples of its direction. `0.0` if
    /// the ray starts inside the volume.
    pub distance: f32,
    /// The unit surface normal at the hit, facing against the ray. For a ray
    /// that starts inside the volume, this points against the ray's main
    /// axis.
    pub normal: Vec3,
}

/// The ray's hit on the unit cell itself, as if the block were a full cube.
pub fn ray_unit_cell(origin: Vec3, direction: Vec3) -> Option<CellRayHit> {
    ray_box(origin, direction, Vec3::ZERO, Vec3::ONE)
}

/// The ray's hit on an axis-aligned box from `min` to `max`.
pub fn ray_box(origin: Vec3, direction: Vec3, min: Vec3, max: Vec3) -> Option<CellRayHit> {
    let mut enter = f32::NEG_INFINITY;
    let mut exit = f32::INFINITY;
    let mut normal = Vec3::ZERO;
    for axis in 0 .. 3 {
        let (o, d) = (origin[axis], direction[axis]);
        if d.abs() < f32::EPSILON {
            if o < min[axis] || o > max[axis] {
                return None;
            }
            continue;
        }
        let (mut near, mut far) = ((min[axis] - o) / d, (max[axis] - o) / d);
        if near > far {
            std::mem::swap(&mut near, &mut far);
        }
        if near > enter {
            enter = near;
            normal = Vec3::ZERO;
            normal[axis] = -d.signum();
        }
        exit = exit.min(far);
        if enter > exit {
            return None;
        }
    }
    finish(enter, exit, normal, direction)
}

/// The ray's hit on the convex volume where `normal · p <= offset` holds for
/// every plane.
fn ray_convex(origin: Vec3, direction: Vec3, planes: &[(Vec3, f32)]) -> Option<CellRayHit> {
    let mut enter = f32::NEG_INFINITY;
    let mut exit = f32::INFINITY;
    let mut normal = Vec3::ZERO;
    for &(plane, offset) in planes {
        let along = plane.dot(direction);
        let distance = offset - plane.dot(origin);
        if along.abs() < f32::EPSILON {
            if distance < 0.0 {
                return None;
            }
            continue;
        }
        let t = distance / along;
        if along < 0.0 {
            if t > enter {
                enter = t;
                normal = plane;
            }
        } else {
            exit = exit.min(t);
        }
        if enter > exit {
            return None;
        }
    }
    finish(enter, exit, normal.normalize_or_zero(), direction)
}

fn finish(enter: f32, exit: f32, normal: Vec3, direction: Vec3) -> Option<CellRayHit> {
    if exit < 0.0 || !enter.is_finite() {
        return None;
    }
    if enter >= 0.0 {
        return Some(CellRayHit {
            distance: enter,
            normal,
        });
    }
    Some(CellRayHit {
        distance: 0.0,
        normal: inside_normal(direction),
    })
}

/// The normal reported for a ray that starts inside a volume: against the
/// ray's main axis.
fn inside_normal(direction: Vec3) -> Vec3 {
    let magnitude = direction.abs();
    let axis = if magnitude.x >= magnitude.y && magnitude.x >= magnitude.z {
        0
    } else if magnitude.y >= magnitude.z {
        1
    } else {
        2
    };
    let mut normal = Vec3::ZERO;
    normal[axis] = -direction[axis].signum();
    normal
}

fn nearest(hits: impl IntoIterator<Item = Option<CellRayHit>>) -> Option<CellRayHit> {
    hits.into_iter()
        .flatten()
        .min_by(|a, b| a.distance.total_cmp(&b.distance))
}

impl Solid {
    fn ray_intersection(&self, origin: Vec3, direction: Vec3) -> Option<CellRayHit> {
        match *self {
            Solid::Boxes(ref boxes) => nearest(
                boxes
                    .iter()
                    .map(|Cuboid { min, max }| ray_box(origin, direction, *min, *max)),
            ),
            Solid::Ramp {
                start,
                end,
                width,
                thickness,
            } => {
                // The top follows y = start + slope * z and the bottom lies
                // `thickness` below it, but never below the floor.
                let slope = end - start;
                ray_convex(
                    origin,
                    direction,
                    &[
                        (Vec3::NEG_X, 0.0),
                        (Vec3::X, width),
                        (Vec3::NEG_Y, 0.0),
                        (Vec3::NEG_Z, 0.0),
                        (Vec3::Z, 1.0),
                        (Vec3::new(0.0, 1.0, -slope), start),
                        (Vec3::new(0.0, -1.0, slope), thickness - start),
                    ],
                )
            }
        }
    }
}

impl ShapeProperties {
    /// Where a ray in the shape's local, unrotated cell space enters the
    /// shape.
    pub fn ray_intersection(self, origin: Vec3, direction: Vec3) -> Option<CellRayHit> {
        self.solid().ray_intersection(origin, direction)
    }
}

impl Block {
    /// Where a ray in cell space, in chunk axes, enters this block's solid
    /// volume, taking its shape and orientation in `state` into account.
    ///
    /// - Empty and composite blocks are never hit: a composite cell's parts are
    ///   tested one by one by whoever owns its chunk.
    /// - Cubes fill the cell.
    /// - Shapes use their exact volume.
    /// - Custom models test the model's triangles from both sides. Without the
    ///   `render` feature their geometry is not loaded and the whole cell is
    ///   used instead.
    pub fn ray_intersection(
        &self,
        state: u16,
        origin: Vec3,
        direction: Vec3,
    ) -> Option<CellRayHit> {
        match self.model() {
            BlockModel::Empty | BlockModel::Composite => None,
            BlockModel::Cube(..) => ray_unit_cell(origin, direction),
            #[cfg(feature = "render")]
            BlockModel::Custom(properties) => {
                // Custom meshes are built in the cell's corner space and
                // rotated around the cell's center like every other model.
                let (local_origin, local_direction, to_world) =
                    self.to_local(state, origin, direction);
                let hit = properties.ray_intersection(local_origin, local_direction)?;
                Some(CellRayHit {
                    distance: hit.distance,
                    normal: to_world * hit.normal,
                })
            }
            #[cfg(not(feature = "render"))]
            BlockModel::Custom(..) => ray_unit_cell(origin, direction),
            BlockModel::Shape(kind, ..) => {
                let (local_origin, local_direction, to_world) =
                    self.to_local(state, origin, direction);
                let hit = ShapeProperties::from_state(*kind, state)
                    .ray_intersection(local_origin, local_direction)?;
                Some(CellRayHit {
                    distance: hit.distance,
                    normal: to_world * hit.normal,
                })
            }
        }
    }

    /// Moves a ray from chunk axes into the block's local axes for a state,
    /// turning around the cell's center. Returns the matrix that turns local
    /// directions back into chunk axes.
    fn to_local(&self, state: u16, origin: Vec3, direction: Vec3) -> (Vec3, Vec3, Mat3) {
        let [right, up, front] = self.basis(state);
        let to_world = Mat3::from_cols(right.as_vec3(), up.as_vec3(), front.as_vec3());
        if [right, up, front] == [IVec3::X, IVec3::Y, IVec3::Z] {
            return (origin, direction, to_world);
        }
        // The basis is orthonormal, so its transpose is its inverse even when
        // mirrored.
        let to_local = to_world.transpose();
        let center = Vec3::splat(0.5);
        (
            to_local * (origin - center) + center,
            to_local * direction,
            to_world,
        )
    }
}

#[cfg(feature = "render")]
impl crate::models::custom::CustomProperties {
    /// Where a ray in the model's cell space hits its triangles, from either
    /// side.
    pub(crate) fn ray_intersection(&self, origin: Vec3, direction: Vec3) -> Option<CellRayHit> {
        let positions = self.mesh().positions();
        let mut best: Option<CellRayHit> = None;
        for triangle in self.mesh().indices().as_chunks::<3>().0 {
            let [a, b, c] = [0, 1, 2].map(|i| Vec3::from(positions[triangle[i] as usize]));
            let Some(distance) = ray_triangle(origin, direction, a, b, c) else {
                continue;
            };
            if best.is_some_and(|hit| hit.distance <= distance) {
                continue;
            }
            let mut normal = (b - a).cross(c - a).normalize_or_zero();
            if normal.dot(direction) > 0.0 {
                normal = -normal;
            }
            best = Some(CellRayHit { distance, normal });
        }
        best
    }
}

/// Möller–Trumbore ray-triangle intersection, from both sides.
#[cfg(feature = "render")]
fn ray_triangle(origin: Vec3, direction: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let (edge1, edge2) = (b - a, c - a);
    let p = direction.cross(edge2);
    let determinant = edge1.dot(p);
    if determinant.abs() < 1e-8 {
        return None;
    }
    let inverse = 1.0 / determinant;
    let s = origin - a;
    let u = s.dot(p) * inverse;
    if !(0.0 ..= 1.0).contains(&u) {
        return None;
    }
    let q = s.cross(edge1);
    let v = direction.dot(q) * inverse;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = edge2.dot(q) * inverse;
    (t >= 0.0).then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rotation::BlockRotation;
    use crate::shape::{Ramp, Slab};

    #[cfg(feature = "render")]
    fn cube() -> crate::models::cube::CubeProperties {
        use crate::models::face::{FaceProperties, TextureRotation};
        let face = FaceProperties {
            texture_layer: 0,
            rotation: TextureRotation::identity(),
        };
        crate::models::cube::CubeProperties {
            tileset: Default::default(),
            top_face: face,
            bottom_face: face,
            north_face: face,
            south_face: face,
            east_face: face,
            west_face: face,
        }
    }

    fn shape(kind: crate::shape::ShapeKind) -> Block {
        Block::new(
            "Shape",
            BlockModel::Shape(
                kind,
                #[cfg(feature = "render")]
                cube(),
            ),
        )
        .with_rotation(BlockRotation::Full)
    }

    #[test]
    fn box_hits_report_entry_face_and_distance() {
        let hit = ray_unit_cell(Vec3::new(0.5, 3.0, 0.5), Vec3::NEG_Y).unwrap();
        assert_eq!(hit.distance, 2.0);
        assert_eq!(hit.normal, Vec3::Y);
        assert!(ray_unit_cell(Vec3::new(1.5, 3.0, 0.5), Vec3::NEG_Y).is_none());
        assert!(ray_unit_cell(Vec3::new(0.5, 3.0, 0.5), Vec3::Y).is_none());
    }

    #[test]
    fn rays_starting_inside_hit_at_zero() {
        let hit = ray_unit_cell(Vec3::splat(0.5), Vec3::X).unwrap();
        assert_eq!(hit.distance, 0.0);
        assert_eq!(hit.normal, Vec3::NEG_X);
    }

    #[test]
    fn slabs_are_hit_on_their_top_not_the_cell_top() {
        let slab = ShapeProperties::Slab(Slab {
            height: 3,
            centered: false,
        });
        let hit = slab
            .ray_intersection(Vec3::new(0.5, 2.0, 0.5), Vec3::NEG_Y)
            .unwrap();
        assert_eq!(hit.distance, 1.5);
        assert_eq!(hit.normal, Vec3::Y);
        // Passing over the slab misses it.
        assert!(
            slab.ray_intersection(Vec3::new(-1.0, 0.75, 0.5), Vec3::X)
                .is_none()
        );
    }

    #[test]
    fn ramps_are_hit_on_their_slope() {
        let ramp = ShapeProperties::Ramp(Ramp::default());
        // Straight down onto the middle of a full ramp from 0 to 1.
        let hit = ramp
            .ray_intersection(Vec3::new(0.5, 2.0, 0.5), Vec3::NEG_Y)
            .unwrap();
        assert!((hit.distance - 1.5).abs() < 1e-5);
        let expected = Vec3::new(0.0, 1.0, -1.0).normalize();
        assert!(hit.normal.distance(expected) < 1e-5);
        // Above the low end of the slope, a horizontal ray misses.
        assert!(
            ramp.ray_intersection(Vec3::new(-1.0, 0.9, 0.2), Vec3::X)
                .is_none()
        );
        assert!(
            ramp.ray_intersection(Vec3::new(-1.0, 0.9, 0.95), Vec3::X)
                .is_some()
        );
    }

    #[test]
    fn rotated_shapes_are_hit_in_chunk_axes() {
        let block = shape(crate::shape::ShapeKind::Slab);
        let state = ShapeProperties::Slab(Slab {
            height: 3,
            centered: false,
        })
        .apply(0);
        // Upside down: the slab fills the top half of the cell.
        let flipped = block.facing(state, IVec3::NEG_Y);
        assert_eq!(block.basis(flipped)[1], IVec3::NEG_Y);
        let hit = block
            .ray_intersection(flipped, Vec3::new(0.5, -1.0, 0.5), Vec3::Y)
            .unwrap();
        assert!((hit.distance - 1.5).abs() < 1e-5);
        assert!(hit.normal.distance(Vec3::NEG_Y) < 1e-5);
        let upright = block
            .ray_intersection(state, Vec3::new(0.5, -1.0, 0.5), Vec3::Y)
            .unwrap();
        assert!((upright.distance - 1.0).abs() < 1e-5);
    }

    #[test]
    fn empty_and_composite_blocks_are_never_hit() {
        for model in [BlockModel::Empty, BlockModel::Composite] {
            let block = Block::new("Block", model);
            assert!(
                block
                    .ray_intersection(0, Vec3::new(0.5, 2.0, 0.5), Vec3::NEG_Y)
                    .is_none()
            );
        }
    }
}
