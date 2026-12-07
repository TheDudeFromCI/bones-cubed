//! Outlines of shapes, for selections and brush previews.

use std::f32::consts::TAU;
use std::sync::Arc;

use bevy::prelude::*;

use crate::shape::{Axis, BlockBox, Shape};

/// Draws the outline of a shape in a world, every frame, with the default
/// gizmo group. Spawn it on any entity; despawn it or remove the component
/// to stop drawing.
#[derive(Component, Clone)]
pub struct ShapePreview {
    /// The [`BWorld`](bones_cubed_world::world::BWorld) entity whose block
    /// space the shape is in.
    pub world: Entity,
    pub shape: Arc<dyn Shape>,
    pub color: Color,
}

pub(crate) fn draw_previews(
    previews: Query<&ShapePreview>,
    worlds: Query<&GlobalTransform>,
    mut gizmos: Gizmos,
) {
    for preview in &previews {
        if let Ok(transform) = worlds.get(preview.world) {
            preview.shape.draw(&mut gizmos, transform, preview.color);
        }
    }
}

const SEGMENTS: usize = 32;

/// Draws the edges of a box of blocks.
pub fn draw_box(gizmos: &mut Gizmos, transform: &GlobalTransform, bounds: BlockBox, color: Color) {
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
    gizmos: &mut Gizmos,
    transform: &GlobalTransform,
    center: Vec3,
    u: Vec3,
    v: Vec3,
    color: Color,
) {
    let points = (0 ..= SEGMENTS).map(|i| {
        let angle = i as f32 / SEGMENTS as f32 * TAU;
        transform.transform_point(center + u * angle.cos() + v * angle.sin())
    });
    gizmos.linestrip(points, color);
}

fn axis_vector(index: usize, length: f32) -> Vec3 {
    let mut vector = Vec3::ZERO;
    vector[index] = length;
    vector
}

/// Draws the ellipsoid inscribed in a box as three ellipses.
pub fn draw_sphere(
    gizmos: &mut Gizmos,
    transform: &GlobalTransform,
    bounds: BlockBox,
    color: Color,
) {
    let (center, half) = (bounds.center(), bounds.half_size());
    for [a, b] in [[0, 1], [0, 2], [1, 2]] {
        let (u, v) = (axis_vector(a, half[a]), axis_vector(b, half[b]));
        draw_ellipse(gizmos, transform, center, u, v, color);
    }
}

/// Draws a cylinder or cone inscribed in a box: an ellipse at each end of the
/// axis, scaled by `ends` (the negative end first), joined by four lines.
pub fn draw_cylinder(
    gizmos: &mut Gizmos,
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
