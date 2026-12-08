//! Slicing triangles where another mesh covers them in the same plane.
//!
//! Two faces in the same plane fight over every pixel: neither is in front of
//! the other, so the depth test picks between them unpredictably. Where one
//! mesh should be drawn over another, the covered parts of the lower mesh's
//! triangles are cut away, and what is left is split into new triangles.

use bevy::prelude::*;

use super::TerrainMesh;

/// How far apart, along their normals, two faces may be and still count as
/// being in the same plane.
const PLANE_DISTANCE: f32 = 1e-3;

/// How closely two face normals must agree, as the cosine of the angle
/// between them, for the faces to count as facing the same way.
const SAME_FACING: f32 = 0.9999;

/// How far a point may be from an edge and still count as on it.
const EDGE_DISTANCE: f32 = 1e-5;

/// Pieces of triangles smaller than this, in square units, are dropped.
const MIN_AREA: f32 = 1e-8;

/// How close two vertices must be to be welded into one position, and how
/// close a vertex must be to an edge to be inserted into it.
const WELD_DISTANCE: f32 = 1e-4;

/// A triangle of a covering mesh, in 3D.
struct Cover {
    corners: [Vec3; 3],
    normal: Vec3,
}

/// Removes the parts of `mesh`'s triangles that a triangle of `cover` covers
/// in the same plane, facing the same way. Triangles that are partly covered
/// are split along the edges of the covering triangles, and the uncovered
/// pieces get texture coordinates, normals and colors interpolated from the
/// triangle they were cut from. If anything is cut, triangles with no area
/// are dropped; otherwise the mesh is left as it was.
pub(super) fn slice(mesh: &mut TerrainMesh, cover: &TerrainMesh) {
    let covers: Vec<Cover> = cover
        .indices
        .chunks_exact(3)
        .filter_map(|triangle| {
            let corners = [triangle[0], triangle[1], triangle[2]]
                .map(|i| Vec3::from(cover.positions[i as usize]));
            let normal = face_normal(corners)?;
            Some(Cover { corners, normal })
        })
        .collect();
    if covers.is_empty() || mesh.indices.is_empty() {
        return;
    }

    let mut out = TerrainMesh::default();
    let mut changed = false;
    for triangle in mesh.indices.chunks_exact(3) {
        let indices = [triangle[0], triangle[1], triangle[2]].map(|i| i as usize);
        let corners = indices.map(|i| Vec3::from(mesh.positions[i]));
        let Some(normal) = face_normal(corners) else {
            changed = true;
            continue;
        };
        let plane = normal.dot(corners[0]);
        let in_plane = |point: Vec3| (normal.dot(point) - plane).abs() <= PLANE_DISTANCE;
        let coplanar: Vec<&Cover> = covers
            .iter()
            .filter(|cover| cover.normal.dot(normal) >= SAME_FACING)
            .filter(|cover| cover.corners.iter().all(|&corner| in_plane(corner)))
            .collect();
        if coplanar.is_empty() {
            out.copy_vertices(mesh, indices);
            continue;
        }

        let flat = Flat::new(normal);
        let triangle_2d = flat.polygon(&corners);
        let mut pieces = vec![triangle_2d.clone()];
        for cover in coplanar {
            let cover = flat.polygon(&cover.corners);
            pieces = pieces
                .iter()
                .flat_map(|piece| subtract(piece, &cover))
                .collect();
            if pieces.is_empty() {
                break;
            }
        }
        if pieces == [triangle_2d.clone()] {
            // The covers in its plane are all beside it.
            out.copy_vertices(mesh, indices);
            continue;
        }
        changed = true;

        // The pieces wind counter-clockwise in 2D; `Flat` keeps the
        // triangle's own winding the same way, so fans keep it too.
        for piece in pieces {
            let vertices: Vec<u32> = piece
                .iter()
                .map(|&point| {
                    let weights = barycentric(&triangle_2d, point);
                    out.push_blend(mesh, indices, weights, flat.lift(point, normal, plane))
                })
                .collect();
            for i in 1 .. vertices.len() - 1 {
                out.indices
                    .extend([vertices[0], vertices[i], vertices[i + 1]]);
            }
        }
    }
    if changed {
        *mesh = out;
    }
}

/// Closes the cracks where meshes meet at T-junctions: places where a corner
/// of one triangle lies inside an edge of another. Rounding leaves gaps
/// along such edges, which show as flickering pixels of whatever is behind.
///
/// First, vertices of all the meshes that are within [`WELD_DISTANCE`] of an
/// earlier one move to exactly its position, so that the corners slicing
/// made on both sides of a cut are in the same place. Then every triangle
/// with a vertex inside one of its edges is split there: the triangle is
/// fanned out from a new vertex at its center to its corners and the
/// inserted points, so that no new triangle is a sliver. New vertices blend
/// the attributes of the corners around them.
pub(super) fn close_seams(meshes: &mut [&mut TerrainMesh]) {
    let mut points: Vec<Vec3> = Vec::new();
    for mesh in meshes.iter_mut() {
        for position in &mut mesh.positions {
            let point = Vec3::from(*position);
            match points
                .iter()
                .find(|other| other.distance_squared(point) <= WELD_DISTANCE * WELD_DISTANCE)
            {
                Some(other) => *position = other.to_array(),
                None => points.push(point),
            }
        }
    }

    for mesh in meshes.iter_mut() {
        let old = std::mem::take(&mut mesh.indices);
        for triangle in old.chunks_exact(3) {
            let indices = [triangle[0], triangle[1], triangle[2]].map(|i| i as usize);
            let corners = indices.map(|i| Vec3::from(mesh.positions[i]));
            // Each edge's inserted points, as weights along the edge.
            let inserted = [0, 1, 2].map(|edge| {
                let (a, b) = (corners[edge], corners[(edge + 1) % 3]);
                let mut along: Vec<f32> = points
                    .iter()
                    .filter_map(|&point| inside_edge(a, b, point))
                    .collect();
                along.sort_by(f32::total_cmp);
                along.dedup();
                along
            });
            if face_normal(corners).is_none() || inserted.iter().all(Vec::is_empty) {
                mesh.indices.extend_from_slice(triangle);
                continue;
            }

            // The corners and inserted points in winding order. The points
            // are placed exactly where the other vertex is.
            let mut ring = Vec::new();
            for edge in 0 .. 3 {
                let next = (edge + 1) % 3;
                ring.push(triangle[edge]);
                for &t in &inserted[edge] {
                    let mut weights = [0.0; 3];
                    weights[edge] = 1.0 - t;
                    weights[next] = t;
                    let position = corners[edge].lerp(corners[next], t);
                    let snapped = points
                        .iter()
                        .copied()
                        .min_by(|p, q| {
                            p.distance_squared(position)
                                .total_cmp(&q.distance_squared(position))
                        })
                        .unwrap_or(position);
                    ring.push(mesh.push_vertex_blend(indices, weights, snapped));
                }
            }
            let center = (corners[0] + corners[1] + corners[2]) / 3.0;
            let center = mesh.push_vertex_blend(indices, [1.0 / 3.0; 3], center);
            for i in 0 .. ring.len() {
                mesh.indices
                    .extend([center, ring[i], ring[(i + 1) % ring.len()]]);
            }
        }
    }
}

/// How far along the edge from `a` to `b` the point is, from 0 to 1, if it
/// lies on the edge and is not one of its ends.
fn inside_edge(a: Vec3, b: Vec3, point: Vec3) -> Option<f32> {
    let edge = b - a;
    let length = edge.length();
    if length <= 2.0 * WELD_DISTANCE {
        return None;
    }
    let along = (point - a).dot(edge) / length;
    let off = (point - a - edge * (along / length)).length();
    (off <= WELD_DISTANCE && along > WELD_DISTANCE && along < length - WELD_DISTANCE)
        .then(|| along / length)
}

impl TerrainMesh {
    /// Adds a vertex at `position` blending three of this mesh's vertices,
    /// and returns its index.
    fn push_vertex_blend(&mut self, indices: [usize; 3], weights: [f32; 3], position: Vec3) -> u32 {
        let from = self.clone_vertices(indices);
        self.push_blend(&from, [0, 1, 2], weights, position)
    }

    /// A mesh of copies of three of this mesh's vertices, without triangles.
    fn clone_vertices(&self, indices: [usize; 3]) -> Self {
        let mut out = Self::default();
        for i in indices {
            out.positions.push(self.positions[i]);
            out.uvs.push(self.uvs[i]);
            out.layers.push(self.layers[i]);
            out.normals.push(self.normals[i]);
            out.colors.push(self.colors[i]);
        }
        out
    }

    /// Copies three vertices of `from` as a new triangle.
    fn copy_vertices(&mut self, from: &Self, indices: [usize; 3]) {
        for i in indices {
            let index = self.positions.len() as u32;
            self.positions.push(from.positions[i]);
            self.uvs.push(from.uvs[i]);
            self.layers.push(from.layers[i]);
            self.normals.push(from.normals[i]);
            self.colors.push(from.colors[i]);
            self.indices.push(index);
        }
    }

    /// Adds a vertex at `position` whose other attributes are a weighted
    /// blend of three vertices of `from`, and returns its index. The layer
    /// is the first vertex's.
    fn push_blend(
        &mut self,
        from: &Self,
        indices: [usize; 3],
        weights: [f32; 3],
        position: Vec3,
    ) -> u32 {
        let blend = |values: [Vec4; 3]| {
            values[0] * weights[0] + values[1] * weights[1] + values[2] * weights[2]
        };
        let uv = blend(indices.map(|i| Vec2::from(from.uvs[i]).extend(0.0).extend(0.0)));
        let normal = blend(indices.map(|i| Vec3::from(from.normals[i]).extend(0.0)))
            .xyz()
            .normalize_or_zero();
        let color = blend(indices.map(|i| Vec4::from(from.colors[i])));

        let index = self.positions.len() as u32;
        self.positions.push(position.to_array());
        self.uvs.push([uv.x, uv.y]);
        self.layers.push(from.layers[indices[0]]);
        self.normals.push(normal.to_array());
        self.colors.push(color.to_array());
        index
    }
}

/// The unit normal of a triangle, by its winding, if it has an area.
fn face_normal(corners: [Vec3; 3]) -> Option<Vec3> {
    let [a, b, c] = corners;
    let cross = (b - a).cross(c - a);
    (cross.length_squared() > MIN_AREA * MIN_AREA * 4.0).then(|| cross.normalize())
}

/// Flattens points of a plane into 2D by dropping the axis the plane's
/// normal leans along most. The other two axes are ordered so that a
/// polygon that winds counter-clockwise around the normal also winds
/// counter-clockwise in 2D.
struct Flat {
    /// The dropped axis, then the two kept ones.
    axes: [usize; 3],
}

impl Flat {
    fn new(normal: Vec3) -> Self {
        let abs = normal.abs();
        let drop = if abs.x >= abs.y && abs.x >= abs.z {
            0
        } else if abs.y >= abs.z {
            1
        } else {
            2
        };
        // (1, 2), (2, 0) and (0, 1) turn counter-clockwise around +X, +Y
        // and +Z; swap them when the normal points the other way.
        let (u, v) = ((drop + 1) % 3, (drop + 2) % 3);
        let axes = if normal[drop] >= 0.0 {
            [drop, u, v]
        } else {
            [drop, v, u]
        };
        Self { axes }
    }

    fn point(&self, point: Vec3) -> Vec2 {
        Vec2::new(point[self.axes[1]], point[self.axes[2]])
    }

    fn polygon(&self, corners: &[Vec3; 3]) -> Vec<Vec2> {
        corners.iter().map(|&corner| self.point(corner)).collect()
    }

    /// The point of the plane `normal · p = plane` that flattens to `point`.
    fn lift(&self, point: Vec2, normal: Vec3, plane: f32) -> Vec3 {
        let [drop, u, v] = self.axes;
        let mut out = Vec3::ZERO;
        out[u] = point.x;
        out[v] = point.y;
        out[drop] = (plane - normal[u] * point.x - normal[v] * point.y) / normal[drop];
        out
    }
}

/// Twice the signed area of a polygon: positive when it winds
/// counter-clockwise.
fn area(polygon: &[Vec2]) -> f32 {
    (0 .. polygon.len())
        .map(|i| polygon[i].perp_dot(polygon[(i + 1) % polygon.len()]))
        .sum()
}

/// The weights of the triangle's corners that blend to `point`.
fn barycentric(triangle: &[Vec2], point: Vec2) -> [f32; 3] {
    let [a, b, c] = [triangle[0], triangle[1], triangle[2]];
    let total = (b - a).perp_dot(c - a);
    let wb = (point - a).perp_dot(c - a) / total;
    let wc = (b - a).perp_dot(point - a) / total;
    [1.0 - wb - wc, wb, wc]
}

/// The parts of a convex polygon outside a convex polygon `cover`, as convex
/// polygons. Both wind counter-clockwise.
fn subtract(polygon: &[Vec2], cover: &[Vec2]) -> Vec<Vec<Vec2>> {
    let (min, max) = bounds(polygon);
    let (cover_min, cover_max) = bounds(cover);
    if min.cmpge(cover_max - EDGE_DISTANCE).any() || max.cmple(cover_min + EDGE_DISTANCE).any() {
        return vec![polygon.to_vec()];
    }

    let mut pieces = Vec::new();
    let mut rest = polygon.to_vec();
    for i in 0 .. cover.len() {
        let (start, end) = (cover[i], cover[(i + 1) % cover.len()]);
        let (inside, outside) = split(&rest, start, end);
        if area(&outside) > MIN_AREA * 2.0 {
            pieces.push(outside);
        }
        rest = inside;
        if area(&rest) <= MIN_AREA * 2.0 {
            return pieces;
        }
    }
    // What is left is inside the cover.
    pieces
}

fn bounds(polygon: &[Vec2]) -> (Vec2, Vec2) {
    polygon
        .iter()
        .fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(min, max), &p| {
            (min.min(p), max.max(p))
        })
}

/// Splits a convex polygon by the line through `start` and `end` into the
/// part on its left (inside a counter-clockwise polygon with that edge) and
/// the part on its right. Points on the line go to both.
fn split(polygon: &[Vec2], start: Vec2, end: Vec2) -> (Vec<Vec2>, Vec<Vec2>) {
    let direction = (end - start).normalize_or_zero();
    let side = |point: Vec2| {
        let distance = direction.perp_dot(point - start);
        if distance > EDGE_DISTANCE {
            1
        } else if distance < -EDGE_DISTANCE {
            -1
        } else {
            0
        }
    };
    let mut left = Vec::new();
    let mut right = Vec::new();
    for i in 0 .. polygon.len() {
        let (a, b) = (polygon[i], polygon[(i + 1) % polygon.len()]);
        let (side_a, side_b) = (side(a), side(b));
        if side_a >= 0 {
            left.push(a);
        }
        if side_a <= 0 {
            right.push(a);
        }
        if side_a * side_b < 0 {
            let da = direction.perp_dot(a - start);
            let db = direction.perp_dot(b - start);
            let crossing = a + (b - a) * (da / (da - db));
            left.push(crossing);
            right.push(crossing);
        }
    }
    (left, right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::{TerrainQuad, TerrainVertex};

    /// A square facing `normal` (+Z or −Z) at depth `z`, from `min` to `max`,
    /// with texture coordinates equal to its x and y.
    fn square(min: Vec2, max: Vec2, z: f32, normal: Vec3) -> TerrainMesh {
        let vertex = |x: f32, y: f32| TerrainVertex {
            position: Vec3::new(x, y, z),
            normal,
            uv: Vec2::new(x, y),
            layer: 3,
            color: Color::WHITE,
        };
        let mut corners = [
            vertex(min.x, min.y),
            vertex(max.x, min.y),
            vertex(max.x, max.y),
            vertex(min.x, max.y),
        ];
        if normal.z < 0.0 {
            corners.reverse();
        }
        let mut mesh = TerrainMesh::default();
        mesh.add_quad(TerrainQuad(corners[0], corners[1], corners[2], corners[3]));
        mesh
    }

    fn total_area(mesh: &TerrainMesh) -> f32 {
        mesh.indices
            .chunks_exact(3)
            .map(|t| {
                let [a, b, c] = [t[0], t[1], t[2]].map(|i| Vec3::from(mesh.positions[i as usize]));
                (b - a).cross(c - a).length() / 2.0
            })
            .sum()
    }

    #[test]
    fn covered_parts_are_cut_away() {
        let mut lower = square(Vec2::ZERO, Vec2::ONE, 0.5, Vec3::Z);
        let upper = square(Vec2::splat(0.25), Vec2::splat(0.75), 0.5, Vec3::Z);
        slice(&mut lower, &upper);
        assert!((total_area(&lower) - 0.75).abs() < 1e-5);
        for triangle in lower.indices.chunks_exact(3) {
            let [a, b, c] = [triangle[0], triangle[1], triangle[2]]
                .map(|i| Vec3::from(lower.positions[i as usize]));
            // Still facing +Z, and nothing left inside the hole.
            assert!((b - a).cross(c - a).z > 0.0);
            let center = (a + b + c) / 3.0;
            assert!(!(center.x > 0.25 && center.x < 0.75 && center.y > 0.25 && center.y < 0.75));
        }
        // New corners interpolate the texture coordinates.
        for (position, uv) in lower.positions.iter().zip(&lower.uvs) {
            assert!((position[0] - uv[0]).abs() < 1e-5 && (position[1] - uv[1]).abs() < 1e-5);
            assert!(lower.layers.iter().all(|&layer| layer == 3));
        }
    }

    #[test]
    fn fully_covered_triangles_disappear() {
        let mut lower = square(Vec2::splat(0.25), Vec2::splat(0.75), 0.0, Vec3::Z);
        let upper = square(Vec2::ZERO, Vec2::ONE, 0.0, Vec3::Z);
        slice(&mut lower, &upper);
        assert_eq!(lower.tri_count(), 0);
    }

    #[test]
    fn only_faces_in_the_same_plane_facing_the_same_way_are_cut() {
        let lower = square(Vec2::ZERO, Vec2::ONE, 0.0, Vec3::Z);
        for upper in [
            square(Vec2::ZERO, Vec2::ONE, 0.0, Vec3::NEG_Z),
            square(Vec2::ZERO, Vec2::ONE, 0.01, Vec3::Z),
            square(Vec2::splat(2.0), Vec2::splat(3.0), 0.0, Vec3::Z),
        ] {
            let mut sliced = lower.clone();
            slice(&mut sliced, &upper);
            assert_eq!(sliced.tri_count(), 2);
            assert_eq!(sliced.positions, lower.positions);
        }
        // Nearly the same plane still counts.
        let mut sliced = lower.clone();
        slice(&mut sliced, &square(Vec2::ZERO, Vec2::ONE, 1e-4, Vec3::Z));
        assert_eq!(sliced.tri_count(), 0);
    }

    #[test]
    fn faces_pointing_down_an_axis_keep_their_winding() {
        let mut lower = square(Vec2::ZERO, Vec2::ONE, 0.0, Vec3::NEG_Z);
        let upper = square(Vec2::new(0.5, 0.0), Vec2::ONE, 0.0, Vec3::NEG_Z);
        slice(&mut lower, &upper);
        assert!((total_area(&lower) - 0.5).abs() < 1e-5);
        for triangle in lower.indices.chunks_exact(3) {
            let [a, b, c] = [triangle[0], triangle[1], triangle[2]]
                .map(|i| Vec3::from(lower.positions[i as usize]));
            assert!((b - a).cross(c - a).z < 0.0);
        }
    }

    /// Whether any vertex of the meshes lies inside an edge of a triangle.
    fn has_t_junction(meshes: &[&TerrainMesh]) -> bool {
        let points: Vec<Vec3> = meshes
            .iter()
            .flat_map(|mesh| mesh.positions.iter().map(|&p| Vec3::from(p)))
            .collect();
        meshes.iter().any(|mesh| {
            mesh.indices.chunks_exact(3).any(|t| {
                let corners = [t[0], t[1], t[2]].map(|i| Vec3::from(mesh.positions[i as usize]));
                (0 .. 3).any(|edge| {
                    let (a, b) = (corners[edge], corners[(edge + 1) % 3]);
                    points.iter().any(|&p| inside_edge(a, b, p).is_some())
                })
            })
        })
    }

    #[test]
    fn seams_get_a_vertex_on_both_sides() {
        // A hole cut in a square: its corners lie inside the square's
        // diagonal and the edges of the cover, and the cut points on the
        // diagonal are made twice, once for each half of the square.
        let mut lower = square(Vec2::ZERO, Vec2::ONE, 0.5, Vec3::Z);
        let mut upper = square(Vec2::splat(0.3), Vec2::splat(0.6), 0.5, Vec3::Z);
        slice(&mut lower, &upper);
        assert!(has_t_junction(&[&lower, &upper]));
        let (lower_area, upper_area) = (total_area(&lower), total_area(&upper));
        close_seams(&mut [&mut lower, &mut upper]);
        assert!(!has_t_junction(&[&lower, &upper]));
        assert!((total_area(&lower) - lower_area).abs() < 1e-5);
        assert!((total_area(&upper) - upper_area).abs() < 1e-5);
        for mesh in [&lower, &upper] {
            for triangle in mesh.indices.chunks_exact(3) {
                let [a, b, c] = [triangle[0], triangle[1], triangle[2]]
                    .map(|i| Vec3::from(mesh.positions[i as usize]));
                // Still facing +Z, with no slivers.
                assert!((b - a).cross(c - a).z > MIN_AREA);
            }
            // Texture coordinates still follow the position.
            for (position, uv) in mesh.positions.iter().zip(&mesh.uvs) {
                assert!((position[0] - uv[0]).abs() < 1e-4 && (position[1] - uv[1]).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn a_corner_on_a_neighbours_edge_splits_it() {
        let mut big = square(Vec2::ZERO, Vec2::ONE, 0.0, Vec3::Z);
        let mut small = square(Vec2::new(1.0, 0.0), Vec2::new(2.0, 0.5), 0.0, Vec3::Z);
        assert!(has_t_junction(&[&big, &small]));
        close_seams(&mut [&mut big, &mut small]);
        assert!(!has_t_junction(&[&big, &small]));
        assert!((total_area(&big) - 1.0).abs() < 1e-5);
        assert_eq!(small.tri_count(), 2);
        // Nothing to fix leaves the meshes alone.
        let mut alone = square(Vec2::ZERO, Vec2::ONE, 0.0, Vec3::Z);
        let before = alone.clone();
        close_seams(&mut [&mut alone]);
        assert_eq!(alone.indices, before.indices);
        assert_eq!(alone.positions, before.positions);
    }

    #[test]
    fn sloped_faces_are_cut_too() {
        // A unit square tilted 45° about X, covered on its lower half.
        let tilt = Transform::from_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_4));
        let mut lower = TerrainMesh::default();
        lower.append(&square(Vec2::ZERO, Vec2::ONE, 0.0, Vec3::Z), tilt);
        let mut upper = TerrainMesh::default();
        upper.append(&square(Vec2::ZERO, Vec2::new(1.0, 0.5), 0.0, Vec3::Z), tilt);
        slice(&mut lower, &upper);
        assert!((total_area(&lower) - 0.5).abs() < 1e-4);
    }
}
