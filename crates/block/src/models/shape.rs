//! Meshes for parametric shapes, textured like a cube.

use bevy::color::Color;
use bevy::math::{Vec2, Vec3};
use bevy::transform::components::Transform;
use bones_cubed_common::mesh::{TerrainMesh, TerrainQuad, TerrainVertex};

use crate::models::cube::CubeProperties;
use crate::models::culling::Culling;
use crate::models::face::FaceProperties;
use crate::shape::{Cuboid, Face, Rect, ShapeProperties, Solid, subtract_all};

pub(crate) fn build(
    properties: &CubeProperties,
    shape: ShapeProperties,
    culling: Culling,
    transform: Transform,
    mesh: &mut TerrainMesh,
) {
    if culling.contains(Culling::CENTER) {
        return;
    }
    let mut out = Emitter {
        properties,
        culling,
        transform,
        mesh,
    };
    match shape.solid() {
        Solid::Boxes(boxes) => out.boxes(&boxes),
        Solid::Ramp { start, end } => out.ramp(start, end),
    }
}

struct Emitter<'a> {
    properties: &'a CubeProperties,
    culling: Culling,
    transform: Transform,
    mesh: &'a mut TerrainMesh,
}

impl Emitter<'_> {
    /// Adds the faces of touching boxes, leaving out the parts where two
    /// boxes meet.
    fn boxes(&mut self, boxes: &[Cuboid]) {
        for (index, cuboid) in boxes.iter().enumerate() {
            for face in Face::ALL {
                let plane = cuboid.face_plane(face);
                let mut rects = vec![cuboid.rect(face.axis)];
                for (other_index, other) in boxes.iter().enumerate() {
                    if other_index == index {
                        continue;
                    }
                    if let Some(rect) = other.face_on_plane(face.opposite(), plane) {
                        rects = subtract_all(rects, rect);
                    }
                }
                for rect in rects {
                    self.rect(face, plane, rect);
                }
            }
        }
    }

    /// A ramp along +Z from `start` high at the south face to `end` at the
    /// north face.
    fn ramp(&mut self, start: f32, end: f32) {
        let bottom = Face {
            axis: 1,
            positive: false,
        };
        self.rect(
            bottom,
            0.0,
            Rect {
                min: [0.0, 0.0],
                max: [1.0, 1.0],
            },
        );
        let (north, south) = (
            Face {
                axis: 2,
                positive: true,
            },
            Face {
                axis: 2,
                positive: false,
            },
        );
        self.rect(
            south,
            0.0,
            Rect {
                min: [0.0, 0.0],
                max: [1.0, start],
            },
        );
        self.rect(
            north,
            1.0,
            Rect {
                min: [0.0, 0.0],
                max: [1.0, end],
            },
        );
        for x in [0.0, 1.0] {
            let face = Face {
                axis: 0,
                positive: x == 1.0,
            };
            if self.is_culled(face, x) {
                continue;
            }
            let normal = face.direction().as_vec3();
            self.polygon(
                [
                    Vec3::new(x, 0.0, 0.0),
                    Vec3::new(x, 0.0, 1.0),
                    Vec3::new(x, end, 1.0),
                    Vec3::new(x, start, 0.0),
                ],
                normal,
                normal,
            );
        }
        let slope = Vec3::new(0.0, 1.0, start - end).normalize();
        self.polygon(
            [
                Vec3::new(0.0, start, 0.0),
                Vec3::new(0.0, end, 1.0),
                Vec3::new(1.0, end, 1.0),
                Vec3::new(1.0, start, 0.0),
            ],
            slope,
            Vec3::Y,
        );
    }

    /// Whether a face on the cell boundary is hidden by its neighbour.
    fn is_culled(&self, face: Face, plane: f32) -> bool {
        let boundary = if face.positive { 1.0 } else { 0.0 };
        if (plane - boundary).abs() > 1e-5 {
            return false;
        }
        let flag = match (face.axis, face.positive) {
            (0, true) => Culling::POS_X,
            (0, false) => Culling::NEG_X,
            (1, true) => Culling::POS_Y,
            (1, false) => Culling::NEG_Y,
            (_, true) => Culling::POS_Z,
            (_, false) => Culling::NEG_Z,
        };
        self.culling.contains(flag)
    }

    fn rect(&mut self, face: Face, plane: f32, rect: Rect) {
        // A ramp end at height 0 has no area.
        if rect.max[0] <= rect.min[0] || rect.max[1] <= rect.min[1] {
            return;
        }
        if self.is_culled(face, plane) {
            return;
        }
        let (u, v) = Face::plane_axes(face.axis);
        let corner = |a: f32, b: f32| {
            let mut position = Vec3::ZERO;
            position[face.axis] = plane;
            position[u] = a;
            position[v] = b;
            position
        };
        let normal = face.direction().as_vec3();
        self.polygon(
            [
                corner(rect.min[0], rect.min[1]),
                corner(rect.max[0], rect.min[1]),
                corner(rect.max[0], rect.max[1]),
                corner(rect.min[0], rect.max[1]),
            ],
            normal,
            normal,
        );
    }

    /// Adds a flat, convex quad. Two corners may coincide, making it a
    /// triangle, as on the side of a ramp that starts at height 0.
    /// `texture` picks the cube face whose texture and UV projection it uses.
    fn polygon(&mut self, mut corners: [Vec3; 4], normal: Vec3, texture: Vec3) {
        // Counter-clockwise when seen from the front. Newell's method finds
        // the winding even when an edge has no length.
        let winding: Vec3 = (0 .. 4)
            .map(|i| corners[i].cross(corners[(i + 1) % 4]))
            .sum();
        if winding.dot(normal) < 0.0 {
            corners.reverse();
        }
        let face = self.face(texture);
        let vertex = |position: Vec3| TerrainVertex {
            position,
            uv: face.rotation.matrix * project(position, texture),
            normal,
            color: Color::WHITE,
            layer: u32::from(face.texture_layer),
        };
        self.mesh.add_quad(
            TerrainQuad(
                vertex(corners[0]),
                vertex(corners[1]),
                vertex(corners[2]),
                vertex(corners[3]),
            ) * self.transform,
        );
    }

    fn face(&self, direction: Vec3) -> &FaceProperties {
        let properties = self.properties;
        match direction.to_array().map(|n| n as i32) {
            [1, 0, 0] => &properties.east_face,
            [-1, 0, 0] => &properties.west_face,
            [0, 1, 0] => &properties.top_face,
            [0, -1, 0] => &properties.bottom_face,
            [0, 0, 1] => &properties.north_face,
            _ => &properties.south_face,
        }
    }
}

/// The UV a cube face would give a point on its plane, so that shapes show
/// the part of the texture a full cube shows at the same spot.
fn project(position: Vec3, direction: Vec3) -> Vec2 {
    let Vec3 { x, y, z } = position;
    match direction.to_array().map(|n| n as i32) {
        [1, 0, 0] => Vec2::new(1.0 - z, 1.0 - y),
        [-1, 0, 0] => Vec2::new(z, 1.0 - y),
        [0, 0, 1] => Vec2::new(x, 1.0 - y),
        [0, 0, -1] => Vec2::new(1.0 - x, 1.0 - y),
        _ => Vec2::new(x, z),
    }
}

#[cfg(test)]
mod tests {
    use bevy::asset::Handle;

    use super::*;
    use crate::models::face::TextureRotation;
    use crate::shape::{Ramp, Slab, Stairs};

    fn cube() -> CubeProperties {
        let face = FaceProperties {
            texture_layer: 0,
            rotation: TextureRotation::identity(),
        };
        CubeProperties {
            tileset: Handle::default(),
            top_face: face,
            bottom_face: face,
            north_face: face,
            south_face: face,
            east_face: face,
            west_face: face,
        }
    }

    fn quads(shape: ShapeProperties, culling: Culling) -> TerrainMesh {
        let mut mesh = TerrainMesh::new();
        build(&cube(), shape, culling, Transform::IDENTITY, &mut mesh);
        mesh
    }

    #[test]
    fn faces_point_outwards() {
        for shape in [
            ShapeProperties::Slab(Slab::default()),
            ShapeProperties::Ramp(Ramp { start: 1, end: 6 }),
            ShapeProperties::Ramp(Ramp { start: 0, end: 8 }),
            ShapeProperties::Ramp(Ramp { start: 5, end: 0 }),
            ShapeProperties::Stairs(Stairs {
                steps: 3,
                inner: true,
                outer: false,
            }),
        ] {
            let mesh = quads(shape, Culling::empty());
            let positions = mesh.positions();
            for (triangle, normal) in mesh
                .indices()
                .chunks(3)
                .map(|t| [t[0], t[1], t[2]].map(|i| Vec3::from(positions[i as usize])))
                .zip(
                    mesh.indices()
                        .chunks(3)
                        .map(|t| Vec3::from(mesh.normals()[t[0] as usize])),
                )
            {
                let [a, b, c] = triangle;
                let area = (b - a).cross(c - a);
                // The collapsed half of a triangular face has no area.
                if area.length_squared() > 0.0 {
                    assert!(area.dot(normal) > 0.0, "{shape:?}");
                }
            }
        }
    }

    #[test]
    fn stairs_hide_the_faces_between_steps() {
        // Two steps: the bottom box has 6 faces, but its top is only
        // visible in front of the upper step. The upper step has no
        // bottom face.
        let mesh = quads(ShapeProperties::Stairs(Stairs::default()), Culling::empty());
        assert_eq!(mesh.tri_count(), 2 * (6 + 5));
    }

    #[test]
    fn ramps_from_the_floor_have_triangle_sides() {
        let mesh = quads(ShapeProperties::Ramp(Ramp::default()), Culling::empty());
        // Bottom, north face, slope and two triangular sides; the south
        // face has no height. A triangle side is a quad with two corners
        // in the same place.
        assert_eq!(mesh.tri_count(), 2 * 5);
        let empty = ShapeProperties::Ramp(Ramp { start: 0, end: 0 });
        assert_eq!(quads(empty, Culling::empty()).tri_count(), 0);
    }

    #[test]
    fn boundary_faces_are_culled() {
        let slab = ShapeProperties::Slab(Slab::default());
        let open = quads(slab, Culling::empty()).tri_count();
        assert_eq!(quads(slab, Culling::NEG_Y).tri_count(), open - 2);
        // The top of a thin slab is inside the cell, so it always shows.
        assert_eq!(quads(slab, Culling::POS_Y).tri_count(), open);
        assert_eq!(quads(slab, Culling::full()).tri_count(), 0);
    }
}
