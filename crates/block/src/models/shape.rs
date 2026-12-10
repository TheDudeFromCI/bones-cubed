//! Meshes for parametric shapes, textured like a cube.

use bevy::color::Color;
use bevy::math::{Mat3, Vec2, Vec3};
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
    // Block states rotate by quarter turns. Snap their UV axes to the cell
    // axes exactly. For an arbitrary model transform, use its local UVs.
    let rotation = Mat3::from_quat(transform.rotation);
    let axes = Mat3::from_cols(
        rotation.x_axis.round(),
        rotation.y_axis.round(),
        rotation.z_axis.round(),
    );
    let uv_axes = if rotation.abs_diff_eq(axes, 1e-5) {
        axes
    } else {
        Mat3::IDENTITY
    };
    let mut out = Emitter {
        properties,
        culling,
        transform,
        uv_axes,
        mesh,
    };
    match shape.solid() {
        Solid::Boxes(boxes) => out.boxes(&boxes),
        Solid::Ramp {
            start,
            end,
            width,
            thickness,
        } => out.ramp(start, end, width, thickness),
    }
}

struct Emitter<'a> {
    properties: &'a CubeProperties,
    culling: Culling,
    transform: Transform,
    uv_axes: Mat3,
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
    /// north face, `width` wide from the west face. Its underside is
    /// `thickness` below the slope, but never below the floor, so a thin ramp
    /// can bend where its underside meets the floor.
    fn ramp(&mut self, start: f32, end: f32, width: f32, thickness: f32) {
        let top = |z: f32| start + (end - start) * z;
        let bottom = |z: f32| (top(z) - thickness).max(0.0);
        // The underside, as (z, y) points from south to north.
        let mut under = vec![(0.0, bottom(0.0))];
        let (low, high) = (start - thickness, end - thickness);
        if low * high < 0.0 {
            // Where the underside leaves the floor.
            under.push((low / (low - high), 0.0));
        }
        under.push((1.0, bottom(1.0)));

        let down = Face {
            axis: 1,
            positive: false,
        };
        for pair in under.windows(2) {
            let [(z0, y0), (z1, y1)] = [pair[0], pair[1]];
            if y0 == 0.0 && y1 == 0.0 {
                self.rect(
                    down,
                    0.0,
                    Rect {
                        min: [0.0, z0],
                        max: [width, z1],
                    },
                );
            } else {
                let normal = Vec3::new(0.0, -(z1 - z0), y1 - y0).normalize();
                self.polygon(
                    [
                        Vec3::new(0.0, y0, z0),
                        Vec3::new(width, y0, z0),
                        Vec3::new(width, y1, z1),
                        Vec3::new(0.0, y1, z1),
                    ],
                    normal,
                    Vec3::NEG_Y,
                );
            }
        }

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
                min: [0.0, bottom(0.0)],
                max: [width, start],
            },
        );
        self.rect(
            north,
            1.0,
            Rect {
                min: [0.0, bottom(1.0)],
                max: [width, end],
            },
        );

        // The sides: the slope on top, then the underside back to the south.
        let mut outline = vec![(0.0, start), (1.0, end)];
        outline.extend(under.iter().rev().copied());
        for x in [0.0, width] {
            let face = Face {
                axis: 0,
                positive: x > 0.0,
            };
            if self.is_culled(face, x) {
                continue;
            }
            let normal = face.direction().as_vec3();
            let corner = |(z, y): (f32, f32)| Vec3::new(x, y, z);
            // A fan of quads; a fifth corner adds a triangle.
            self.polygon(
                [outline[0], outline[1], outline[2], outline[3]].map(corner),
                normal,
                normal,
            );
            if let Some(&last) = outline.get(4) {
                self.polygon(
                    [outline[0], outline[3], last, last].map(corner),
                    normal,
                    normal,
                );
            }
        }

        let slope = Vec3::new(0.0, 1.0, start - end).normalize();
        self.polygon(
            [
                Vec3::new(0.0, start, 0.0),
                Vec3::new(0.0, end, 1.0),
                Vec3::new(width, end, 1.0),
                Vec3::new(width, start, 0.0),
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
        let signed_area = winding.dot(normal);
        // A thin ramp starting at the floor can have a collapsed last fan face.
        if signed_area.abs() <= f32::EPSILON {
            return;
        }
        if signed_area < 0.0 {
            corners.reverse();
        }
        let face = self.face(texture);
        let direction = self.uv_axes * texture;
        let center = Vec3::splat(0.5);
        let uv_center = Vec2::splat(0.5);
        let vertex = |position: Vec3| TerrainVertex {
            position,
            // Keep the local face's tile, with the UVs of the corresponding
            // placed cube face. Mirroring reflects geometry and UVs together.
            uv: (uv_center
                + face.rotation.matrix
                    * (project(center + self.uv_axes * (position - center), direction)
                        - uv_center))
                .clamp(Vec2::ZERO, Vec2::ONE),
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
    use crate::shape::{Ramp, RampProfile, Slab, Stairs};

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
    fn shapes_use_upright_cube_uvs_across_states_and_orientations() {
        use crate::asset::Block;
        use crate::filelayout::BlockTextureLayout;
        use crate::filelayout::TextureRotationLayout::*;
        use crate::models::{BlockModel, cube as cube_model};
        use crate::rotation::{BlockRotation, MIRRORED};
        use crate::shape::ShapeKind;

        let directions = [
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
            Vec3::X,
            Vec3::NEG_X,
        ];
        let mut reference = TerrainMesh::new();
        cube_model::build(
            &cube(),
            Culling::empty(),
            Transform::IDENTITY,
            &mut reference,
        );
        // Recover the UV axes from the corresponding full face of a cube.
        let cube_axes = |direction: Vec3| {
            let face = directions
                .iter()
                .position(|&normal| normal == direction)
                .unwrap();
            let corners = &reference.positions()[face * 4 .. face * 4 + 4];
            let uvs = &reference.tex_coords()[face * 4 .. face * 4 + 4];
            let corner =
                |uv| Vec3::from(corners[uvs.iter().position(|&value| value == uv).unwrap()]);
            let origin = corner([0.0, 0.0]);
            (
                origin,
                corner([1.0, 0.0]) - origin,
                corner([0.0, 1.0]) - origin,
            )
        };
        let origin = Vec3::new(3.0, 4.0, 5.0);
        let center = Vec3::splat(0.5);
        for (kind, variants) in ShapeKind::ALL.into_iter().zip([16, 1024, 64, 128, 16]) {
            for bits in 0 .. variants {
                let shape = ShapeProperties::from_bits(kind, bits);
                let mut properties = cube();
                let rotations = std::array::from_fn::<_, 6, _>(|index| {
                    BlockTextureLayout {
                        rotation: [Rotate0, Rotate90, Rotate180, Rotate270]
                            [(index + usize::from(bits)) % 4],
                        mirror_x: bits & 0b100 != 0,
                        mirror_y: bits & 0b1000 != 0,
                        ..Default::default()
                    }
                    .tex_rotation()
                });
                for (index, face) in [
                    &mut properties.top_face,
                    &mut properties.bottom_face,
                    &mut properties.north_face,
                    &mut properties.south_face,
                    &mut properties.east_face,
                    &mut properties.west_face,
                ]
                .into_iter()
                .enumerate()
                {
                    face.texture_layer = index as u16;
                    face.rotation = rotations[index];
                }
                let block = Block::new("shape", BlockModel::Shape(kind, properties))
                    .with_rotation(BlockRotation::Full);

                for index in 0 .. 24 {
                    let [right, up, front] = block.basis(index).map(|axis| axis.as_vec3());
                    for mirrored in [false, true] {
                        let state = shape.apply(index | if mirrored { MIRRORED } else { 0 });
                        let mut mesh = TerrainMesh::default();
                        block.append_mesh(state, Culling::empty(), origin, &mut mesh);
                        let context =
                            || format!("{shape:?}, rotation {index}, mirrored {mirrored}");
                        assert!(!mesh.indices().is_empty(), "{}", context());
                        for quad in (0 .. mesh.positions().len()).step_by(4) {
                            let layer = mesh.layers()[quad] as usize;
                            let normal = directions[layer];
                            let (start, u, v) =
                                cube_axes(right * normal.x + up * normal.y + front * normal.z);
                            let uv = std::array::from_fn::<_, 4, _>(|corner| {
                                let index = quad + corner;
                                let mut position = Vec3::from(mesh.positions()[index]) - origin;
                                if mirrored {
                                    // Undo the geometric reflection to recover
                                    // the original texture.
                                    position -= 2.0 * right * right.dot(position - center);
                                }
                                let point = position - start;
                                let reference_uv = Vec2::new(point.dot(u), point.dot(v));
                                let expected = rotations[layer].matrix
                                    * (reference_uv - Vec2::splat(0.5))
                                    + Vec2::splat(0.5);
                                let actual = Vec2::from(mesh.tex_coords()[index]);
                                assert!(
                                    actual.cmpge(Vec2::ZERO).all() && actual.cmple(Vec2::ONE).all(),
                                    "{}: UV {actual:?}",
                                    context()
                                );
                                assert!(
                                    actual.abs_diff_eq(expected, 1e-5),
                                    "{}: UV {actual:?}, expected {expected:?}",
                                    context()
                                );
                                actual
                            });
                            let area = (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]).abs()
                                + (uv[2] - uv[0]).perp_dot(uv[3] - uv[0]).abs();
                            assert!(area > 1e-6, "{}: degenerate face {uv:?}", context());
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn faces_point_outwards() {
        for shape in [
            ShapeProperties::Slab(Slab::default()),
            ShapeProperties::Ramp(Ramp {
                start: 1,
                end: 6,
                ..Ramp::default()
            }),
            ShapeProperties::Ramp(Ramp::default()),
            ShapeProperties::Ramp(Ramp {
                start: 5,
                end: 1,
                ..Ramp::default()
            }),
            ShapeProperties::Ramp(Ramp {
                profile: RampProfile::Thickness(2),
                ..Ramp::default()
            }),
            ShapeProperties::Ramp(Ramp {
                start: 7,
                end: 1,
                profile: RampProfile::Thickness(3),
            }),
            ShapeProperties::Ramp(Ramp {
                start: 4,
                end: 8,
                profile: RampProfile::Thickness(1),
            }),
            ShapeProperties::Ramp(Ramp {
                profile: RampProfile::Width(2),
                ..Ramp::default()
            }),
            ShapeProperties::Stairs(Stairs {
                steps: 3,
                inner: true,
                outer: false,
            }),
        ] {
            assert_faces_point_outwards(&quads(shape, Culling::empty()), &format!("{shape:?}"));
        }
    }

    fn assert_faces_point_outwards(mesh: &TerrainMesh, context: &str) {
        let positions = mesh.positions();
        for triangle in mesh.indices().chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|i| Vec3::from(positions[triangle[i] as usize]));
            let normal = Vec3::from(mesh.normals()[triangle[0] as usize]);
            let area = (b - a).cross(c - a);
            // The collapsed half of a triangular face has no area.
            if area.length_squared() > 0.0 {
                assert!(area.dot(normal) > 0.0, "{context}");
            }
        }
    }

    #[test]
    fn mirrored_blocks_are_reflected_and_face_outwards() {
        use crate::asset::Block;
        use crate::models::BlockModel;
        use crate::rotation::{BlockRotation, MIRRORED, RotationAxis};
        use crate::shape::ShapeKind;

        let shape = ShapeProperties::Stairs(Stairs {
            steps: 1,
            inner: true,
            outer: false,
        });
        let block = Block::new("stairs", BlockModel::Shape(ShapeKind::Stairs, cube()))
            .with_rotation(BlockRotation::Full);
        let origin = Vec3::new(3.0, 4.0, 5.0);
        let mesh = |state| {
            let mut mesh = TerrainMesh::new();
            block.append_mesh(state, Culling::empty(), origin, &mut mesh);
            mesh
        };
        // Corner positions in sixteenths, sorted, so that meshes can be
        // compared as sets of points.
        let points = |positions: &mut dyn Iterator<Item = Vec3>| {
            let mut points: Vec<_> = positions
                .map(|p| (p * 16.0).round().as_ivec3().to_array())
                .collect();
            points.sort();
            points
        };
        for index in 0 .. 24 {
            let state = shape.apply(index);
            let plain = mesh(state);
            for (axis, normal) in [
                (RotationAxis::X, Vec3::X),
                (RotationAxis::Y, Vec3::Y),
                (RotationAxis::Z, Vec3::Z),
            ] {
                let mirrored_state = block.mirror(state, axis);
                assert_ne!(mirrored_state & MIRRORED, state & MIRRORED);
                let mirrored = mesh(mirrored_state);
                assert_faces_point_outwards(&mirrored, &format!("{index} {axis:?}"));
                // Every corner is the reflection of one in the unmirrored
                // block, across the middle of the cell.
                let middle = origin + 0.5;
                let reflect = |p: Vec3| p - 2.0 * normal * normal.dot(p - middle);
                assert_eq!(
                    points(&mut mirrored.positions().iter().map(|&p| Vec3::from(p))),
                    points(&mut plain.positions().iter().map(|&p| reflect(Vec3::from(p)))),
                    "{index} {axis:?}"
                );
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
    }

    #[test]
    fn thin_ramps_bend_where_they_reach_the_floor() {
        // A panel a quarter deep: its underside lies on the floor for the
        // first quarter, then follows the slope.
        let thin = ShapeProperties::Ramp(Ramp {
            profile: RampProfile::Thickness(2),
            ..Ramp::default()
        });
        let mesh = quads(thin, Culling::empty());
        // Slope, flat and sloped underside, north face, and two side quads.
        // The otherwise fifth corner lies on the bottom edge of each side.
        assert_eq!(mesh.tri_count(), 2 * (1 + 2 + 1 + 2));
        let lowest_north = mesh
            .positions()
            .iter()
            .filter(|p| p[2] == 1.0)
            .map(|p| p[1])
            .fold(f32::MAX, f32::min);
        assert_eq!(lowest_north, 0.75);
        // Hanging clear of the floor, it covers no face.
        assert!(!thin.covers_face(bevy::math::IVec3::NEG_Y));
        assert!(!thin.covers_face(bevy::math::IVec3::Z));
    }

    #[test]
    fn narrow_ramps_stand_against_the_west_face() {
        let narrow = ShapeProperties::Ramp(Ramp {
            profile: RampProfile::Width(2),
            ..Ramp::default()
        });
        let mesh = quads(narrow, Culling::empty());
        assert!(mesh.positions().iter().all(|p| p[0] <= 0.25));
        // Its east side is inside the cell, so culling the east face keeps
        // it, while the west side on the boundary goes.
        let open = mesh.tri_count();
        assert_eq!(quads(narrow, Culling::POS_X).tri_count(), open);
        assert_eq!(quads(narrow, Culling::NEG_X).tri_count(), open - 2);
        assert!(!narrow.covers_face(bevy::math::IVec3::NEG_Y));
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
