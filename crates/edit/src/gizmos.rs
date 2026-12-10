//! Outlines of shapes, for selections and brush previews.

use std::f32::consts::TAU;
use std::sync::Arc;

use bevy::prelude::*;

use crate::shape::{Axis, BlockBox, Shape};

/// Draws the outline of a shape in a world, every frame. Add
/// [`ThickOutline`] to use wider preview lines. Despawn the entity or
/// remove the component to stop drawing.
#[derive(Component, Clone)]
pub struct ShapePreview {
    /// The [`BWorld`](bones_cubed_world::world::BWorld) entity whose block
    /// space the shape is in.
    pub world: Entity,
    pub shape: Arc<dyn Shape>,
    pub color: Color,
}

/// Uses the dedicated wide-line group for a [ShapePreview].
#[derive(Component)]
pub struct ThickOutline;

#[derive(Default, Reflect, GizmoConfigGroup)]
pub(crate) struct ThickPreviewGroup;

/// Draws line segments for a shape outline, independently of its gizmo group.
pub trait Outline {
    /// Draws one colored segment in world space.
    fn line(&mut self, start: Vec3, end: Vec3, color: Color);
}

impl<G: GizmoConfigGroup> Outline for Gizmos<'_, '_, G> {
    fn line(&mut self, start: Vec3, end: Vec3, color: Color) {
        std::ops::DerefMut::deref_mut(self).line(start, end, color);
    }
}

pub(crate) fn configure(app: &mut App) {
    app.init_gizmo_group::<ThickPreviewGroup>();
    let mut store = app.world_mut().resource_mut::<GizmoConfigStore>();
    let (config, _) = store.config_mut::<ThickPreviewGroup>();
    config.line.width = 3.0;
    config.depth_bias = -0.001;
}

pub(crate) fn draw_previews(
    previews: Query<(&ShapePreview, Has<ThickOutline>)>,
    worlds: Query<&GlobalTransform>,
    mut gizmos: Gizmos,
    mut thick: Gizmos<ThickPreviewGroup>,
) {
    for (preview, wide) in &previews {
        if let Ok(transform) = worlds.get(preview.world) {
            if wide {
                preview
                    .shape
                    .draw_outline(&mut thick, transform, preview.color);
            } else {
                preview.shape.draw(&mut gizmos, transform, preview.color);
            }
        }
    }
}

const SEGMENTS: usize = 24;
const MAX_SPHERE_RINGS: u32 = 32;

/// Draws the edges of a box of blocks.
pub fn draw_box(
    gizmos: &mut dyn Outline,
    transform: &GlobalTransform,
    bounds: BlockBox,
    color: Color,
) {
    let min = bounds.min().as_vec3();
    let max = bounds.max().as_vec3() + Vec3::ONE;
    let corner = |i: usize| {
        transform.transform_point(Vec3::new(
            if i & 1 == 0 { min.x } else { max.x },
            if i & 2 == 0 { min.y } else { max.y },
            if i & 4 == 0 { min.z } else { max.z },
        ))
    };
    for i in 0 .. 8 {
        for bit in [1, 2, 4] {
            if i & bit == 0 {
                gizmos.line(corner(i), corner(i | bit), color);
            }
        }
    }
}

/// Draws an ellipse in block space: `center` plus `cos * u + sin * v`.
fn draw_ellipse(
    gizmos: &mut dyn Outline,
    transform: &GlobalTransform,
    center: Vec3,
    u: Vec3,
    v: Vec3,
    color: Color,
) {
    let mut previous = transform.transform_point(center + u);
    for i in 1 ..= SEGMENTS {
        let angle = i as f32 / SEGMENTS as f32 * TAU;
        let point = transform.transform_point(center + u * angle.cos() + v * angle.sin());
        gizmos.line(previous, point, color);
        previous = point;
    }
}

fn axis_vector(index: usize, length: f32) -> Vec3 {
    let mut vector = Vec3::ZERO;
    vector[index] = length;
    vector
}

/// Draws the ellipsoid's three great ellipses and the horizontal cross-section
/// through the center of each block layer. Tall shapes sample up to 32 layers.
pub fn draw_sphere(
    gizmos: &mut dyn Outline,
    transform: &GlobalTransform,
    bounds: BlockBox,
    color: Color,
) {
    let (center, half) = (bounds.center(), bounds.half_size());
    for [a, b] in [[0, 1], [0, 2], [1, 2]] {
        let (u, v) = (axis_vector(a, half[a]), axis_vector(b, half[b]));
        draw_ellipse(gizmos, transform, center, u, v, color);
    }
    let height = bounds.size().y;
    for layer in sphere_ring_layers(height) {
        let offset = layer as f32 + 0.5 - half.y;
        // Odd heights already have a great ellipse at this layer.
        if offset == 0.0 {
            continue;
        }
        let radius = (1.0 - (offset / half.y).powi(2)).max(0.0).sqrt();
        draw_ellipse(
            gizmos,
            transform,
            center + Vec3::Y * offset,
            Vec3::X * half.x * radius,
            Vec3::Z * half.z * radius,
            color,
        );
    }
}

fn sphere_ring_layers(height: u32) -> impl Iterator<Item = u32> {
    let rings = height.min(MAX_SPHERE_RINGS);
    (0 .. rings).map(move |ring| {
        let span = u64::from(height - 1);
        (u64::from(ring) * span / u64::from((rings - 1).max(1))) as u32
    })
}

/// Draws a cylinder or cone inscribed in a box: an ellipse at each end of the
/// axis, scaled by `ends` (the negative end first), joined by four lines.
pub fn draw_cylinder(
    gizmos: &mut dyn Outline,
    transform: &GlobalTransform,
    bounds: BlockBox,
    axis: Axis,
    ends: [f32; 2],
    color: Color,
) {
    let (center, half) = (bounds.center(), bounds.half_size());
    let along = axis_vector(axis.index(), half[axis.index()]);
    let [a, b] = axis.others();
    let (u, v) = (axis_vector(a, half[a]), axis_vector(b, half[b]));
    let [start, end] = [center - along, center + along];
    for (point, scale) in [(start, ends[0]), (end, ends[1])] {
        if scale > 0.0 {
            draw_ellipse(gizmos, transform, point, u * scale, v * scale, color);
        }
    }
    for side in [u, -u, v, -v] {
        gizmos.line(
            transform.transform_point(start + side * ends[0]),
            transform.transform_point(end + side * ends[1]),
            color,
        );
    }
}

#[cfg(test)]
mod tests {
    use bones_cubed_world::pos::BlockPos;

    use super::*;

    #[test]
    fn spheres_show_each_small_layer_and_sample_tall_shapes() {
        assert_eq!(sphere_ring_layers(1).collect::<Vec<_>>(), [0]);
        assert_eq!(sphere_ring_layers(5).collect::<Vec<_>>(), [0, 1, 2, 3, 4]);
        let tall: Vec<_> = sphere_ring_layers(120).collect();
        assert_eq!(tall.len(), 32);
        assert_eq!((tall.first(), tall.last()), (Some(&0), Some(&119)));
        assert!(tall.is_sorted());

        #[derive(Default)]
        struct Segments(Vec<(Vec3, Vec3)>);
        impl Outline for Segments {
            fn line(&mut self, a: Vec3, b: Vec3, _: Color) {
                self.0.push((a, b));
            }
        }
        let mut lines = Segments::default();
        let bounds = BlockBox::from_corners(BlockPos::default(), BlockPos::new(4, 4, 4));
        draw_sphere(&mut lines, &GlobalTransform::IDENTITY, bounds, Color::WHITE);
        for y in [0.5, 1.5, 2.5, 3.5, 4.5] {
            assert_eq!(
                lines.0.iter().filter(|(a, b)| a.y == y && b.y == y).count(),
                SEGMENTS
            );
        }
    }
}
