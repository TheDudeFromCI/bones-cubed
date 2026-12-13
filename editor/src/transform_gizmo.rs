//! Handles in the viewport that move, turn and mirror the selection, a
//! paste or move being positioned, and the block the Edit block tool
//! inspects.
//!
//! Arrows move the selection or paste a block at a time as they are
//! dragged. Rings turn it a quarter turn around their axis when clicked,
//! and mirror plates, past the +X, +Y and +Z arrows, mirror it along that
//! axis. Alt+click turns the other way. A selection starts a move as soon as
//! one of its handles is used.

use std::f32::consts::TAU;

use bevy::picking::hover::HoverMap;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bones_cubed::block::rotation::RotationAxis;
use bones_cubed::edit::shape::{Axis, BlockBox};

use crate::document::Editor;
use crate::tools::{UiNodes, pointer_over_ui};

/// How close, in pixels, the pointer must be to an arrow or ring.
const PICK_DISTANCE: f32 = 8.0;
/// The handles' size, as a fraction of their distance from the camera.
const SCREEN_SCALE: f32 = 0.045;
/// The gap, in blocks, between the box and its handles.
const BUFFER: f32 = 1.0;
/// Arcs in each ring, with gaps between them.
const RING_ARCS: usize = 3;
/// The part of each arc's share of the ring that the arc covers.
const ARC_FILL: f32 = 0.8;
/// Points in each arc.
const ARC_SEGMENTS: usize = 14;

const AXIS_COLORS: [Color; 3] = [
    Color::srgb(1.0, 0.40, 0.34),
    Color::srgb(0.43, 0.91, 0.53),
    Color::srgb(0.37, 0.65, 1.0),
];
const HOVER_COLOR: Color = Color::srgb(1.0, 0.92, 0.45);
/// The edges of the composite part being edited.
const OUTLINE_COLOR: Color = Color::srgb(1.0, 0.55, 0.15);

/// Draws the handles over the world.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub(crate) struct TransformGizmos;

/// Draws the handles on top of the blocks, with wide lines.
pub(crate) fn configure(mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<TransformGizmos>();
    config.line.width = 3.0;
    config.depth_bias = -1.0;
}

/// What the handles act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GizmoKind {
    /// The selection. Using a handle starts a move.
    Selection,
    /// A paste or move being positioned.
    Paste,
    /// One block or fixed actor, which turns around the axes in `turn` and
    /// mirrors along the axes in `mirror`. It does not move.
    Block { turn: [bool; 3], mirror: [bool; 3] },
}

impl GizmoKind {
    fn moves(self) -> bool {
        !matches!(self, Self::Block { .. })
    }

    /// Whether it has a ring around `axis`.
    fn turns(self, axis: usize) -> bool {
        match self {
            Self::Block { turn, .. } => turn[axis],
            _ => true,
        }
    }

    fn mirrors(self, axis: usize) -> bool {
        match self {
            Self::Block { mirror, .. } => mirror[axis],
            _ => true,
        }
    }
}

/// The box the handles surround, in the block coordinates of `world`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GizmoTarget {
    pub world: Entity,
    pub bounds: BlockBox,
    pub kind: GizmoKind,
}

/// What using a handle asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GizmoAction {
    /// Move by these blocks.
    Move(IVec3),
    /// Turn by quarter turns around an axis, counterclockwise seen from the
    /// axis' positive end (like `Block::rotate_around`): `1` for a click,
    /// `-1` for Alt+click.
    Turn(RotationAxis, i32),
    /// Mirror along an axis.
    Mirror(Axis),
}

/// One handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grip {
    /// The arrow along an axis, `1` or `-1`.
    Arrow(usize, i32),
    /// The ring around an axis.
    Ring(usize),
    /// The mirror plate past the axis' positive arrow.
    Plate(usize),
}

/// An arrow being dragged.
#[derive(Debug, Clone, Copy)]
struct ArrowDrag {
    grip: Grip,
    /// The arrow's line in world space when the drag started.
    origin: Vec3,
    direction: Vec3,
    /// World units in a block along the arrow.
    block_length: f32,
    /// Where along the line the drag started, in blocks.
    start: f32,
    /// Blocks moved so far.
    moved: i32,
}

/// The handles' target, hover, drag, and the actions they asked for this
/// frame.
#[derive(Resource, Default)]
pub(crate) struct TransformGizmo {
    target: Option<GizmoTarget>,
    hovered: Option<Grip>,
    drag: Option<ArrowDrag>,
    actions: Vec<(GizmoKind, GizmoAction)>,
    /// Edges to draw over the world in the next frame, in the target
    /// world's block coordinates.
    outline: Vec<[Vec3; 2]>,
}

impl TransformGizmo {
    /// Sets what the handles surround from the next frame on.
    pub(crate) fn set_target(&mut self, target: Option<GizmoTarget>) {
        self.target = target;
    }

    /// Draws these edges in the target's world in the next frame only, as
    /// the outline of a composite part.
    pub(crate) fn set_outline(&mut self, edges: Vec<[Vec3; 2]>) {
        self.outline = edges;
    }

    #[cfg(test)]
    pub(crate) fn outline(&self) -> &[[Vec3; 2]] {
        &self.outline
    }

    /// Whether the pointer is on a handle, or dragging one, so the tools
    /// ignore it.
    pub(crate) fn captures_pointer(&self) -> bool {
        self.hovered.is_some() || self.drag.is_some()
    }

    /// Whether an arrow is being dragged.
    pub(crate) fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Queues an action as if a handle of `kind` was used.
    #[cfg(test)]
    pub(crate) fn push_for_test(&mut self, kind: GizmoKind, action: GizmoAction) {
        self.actions.push((kind, action));
    }

    /// Takes the actions of the handles of targets of these kinds.
    pub(crate) fn take_actions(&mut self, kinds: impl Fn(GizmoKind) -> bool) -> Vec<GizmoAction> {
        let mut taken = Vec::new();
        self.actions.retain(|(kind, action)| {
            let take = kinds(*kind);
            if take {
                taken.push(*action);
            }
            !take
        });
        taken
    }
}

const fn unit(axis: usize) -> Vec3 {
    match axis {
        0 => Vec3::X,
        1 => Vec3::Y,
        _ => Vec3::Z,
    }
}

/// The other two axes, in order.
const fn across(axis: usize) -> (usize, usize) {
    match axis {
        0 => (1, 2),
        1 => (2, 0),
        _ => (0, 1),
    }
}

const ROTATION_AXES: [RotationAxis; 3] = [RotationAxis::X, RotationAxis::Y, RotationAxis::Z];
const MIRROR_AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

/// Where the handles are, in block coordinates.
struct Layout {
    kind: GizmoKind,
    center: Vec3,
    half: Vec3,
    /// The handles' size in blocks.
    size: f32,
}

impl Layout {
    fn new(kind: GizmoKind, bounds: BlockBox, size: f32) -> Self {
        Self {
            kind,
            center: bounds.center(),
            half: bounds.size().as_vec3() / 2.0,
            size,
        }
    }

    fn grips(&self) -> Vec<Grip> {
        let mut grips = Vec::new();
        for axis in 0 .. 3 {
            if self.kind.moves() {
                grips.extend([Grip::Arrow(axis, 1), Grip::Arrow(axis, -1)]);
            }
            if self.kind.turns(axis) {
                grips.push(Grip::Ring(axis));
            }
            if self.kind.mirrors(axis) {
                grips.push(Grip::Plate(axis));
            }
        }
        grips
    }

    /// An arrow's start and end.
    fn arrow(&self, axis: usize, sign: i32) -> (Vec3, Vec3) {
        let direction = unit(axis) * sign as f32;
        let start = self.center + direction * (self.half[axis] + BUFFER);
        (start, start + direction * 1.6 * self.size)
    }

    fn ring_radius(&self, axis: usize) -> f32 {
        let (u, v) = across(axis);
        // Measured from the box's corners, so the ring stays clear of it.
        self.half[u].hypot(self.half[v]) + BUFFER
    }

    /// A ring's arcs, each from its first point to its last in the
    /// direction of a positive turn.
    fn ring(&self, axis: usize) -> Vec<Vec<Vec3>> {
        let (u, v) = across(axis);
        let radius = self.ring_radius(axis);
        let share = TAU / RING_ARCS as f32;
        (0 .. RING_ARCS)
            .map(|arc| {
                // Centered on the share, so the gaps are even.
                let start = share * (arc as f32 + (1.0 - ARC_FILL) / 2.0);
                (0 ..= ARC_SEGMENTS)
                    .map(|i| {
                        let angle = start + share * ARC_FILL * i as f32 / ARC_SEGMENTS as f32;
                        self.center + (unit(u) * angle.cos() + unit(v) * angle.sin()) * radius
                    })
                    .collect()
            })
            .collect()
    }

    /// The two lines of an arrowhead at the end of `arc`, or at its start
    /// when `reverse`, pointing the way the arc turns.
    fn arc_tip(&self, arc: &[Vec3], reverse: bool) -> [(Vec3, Vec3); 2] {
        let (tip, before) = if reverse {
            (arc[0], arc[1])
        } else {
            (arc[arc.len() - 1], arc[arc.len() - 2])
        };
        let back = (before - tip).normalize_or_zero() * 0.4 * self.size;
        let out = (tip - self.center).normalize_or_zero() * 0.25 * self.size;
        [(tip, tip + back + out), (tip, tip + back - out)]
    }

    /// A mirror plate's center and corners, closed.
    fn plate(&self, axis: usize) -> (Vec3, Vec<Vec3>) {
        // Past the arrow, or outside the rings of a block.
        let reach = if self.kind.moves() {
            self.half[axis] + BUFFER + 2.15 * self.size
        } else {
            (0 .. 3)
                .filter(|ring| self.kind.turns(*ring))
                .map(|ring| self.ring_radius(ring) + 0.5 * self.size)
                .fold(self.half[axis] + BUFFER + 0.3 * self.size, f32::max)
        };
        let center = self.center + unit(axis) * reach;
        let (u, v) = across(axis);
        let (u, v) = (unit(u) * 0.3 * self.size, unit(v) * 0.3 * self.size);
        let corners = vec![
            center - u - v,
            center + u - v,
            center + u + v,
            center - u + v,
            center - u - v,
        ];
        (center, corners)
    }
}

/// The distance from `point` to the segment from `a` to `b`.
/// The edges of a mesh's shape: every triangle edge except those between
/// two triangles in the same plane, such as the diagonals of its quads.
pub(crate) fn mesh_edges(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[Vec3; 2]> {
    // Vertices are repeated per face, so edges are matched by position.
    let key = |point: Vec3| (point * 1024.0).round().as_ivec3().to_array();
    // Each edge's key, its ends, and the normals of the triangles beside it.
    type Edge = ([[i32; 3]; 2], [Vec3; 2], Vec<Vec3>);
    let mut edges: Vec<Edge> = Vec::new();
    for triangle in indices.as_chunks::<3>().0 {
        let points = triangle.map(|index| Vec3::from(positions[index as usize]));
        let normal = (points[1] - points[0])
            .cross(points[2] - points[0])
            .normalize_or_zero();
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            let (mut from, mut to) = (points[a], points[b]);
            if key(from) > key(to) {
                (from, to) = (to, from);
            }
            let id = [key(from), key(to)];
            match edges.iter_mut().find(|(other, ..)| *other == id) {
                Some((_, _, normals)) => normals.push(normal),
                None => edges.push((id, [from, to], vec![normal])),
            }
        }
    }
    edges
        .into_iter()
        .filter(|(_, _, normals)| !(normals.len() == 2 && normals[0].dot(normals[1]) > 0.999))
        .map(|(_, edge, _)| edge)
        .collect()
}

fn segment_distance(point: Vec2, a: Vec2, b: Vec2) -> f32 {
    let along = b - a;
    let t = if along == Vec2::ZERO {
        0.0
    } else {
        ((point - a).dot(along) / along.length_squared()).clamp(0.0, 1.0)
    };
    point.distance(a + along * t)
}

/// Whether `point` is inside the convex polygon `corners`.
fn inside(point: Vec2, corners: &[Vec2]) -> bool {
    let mut sign = 0.0;
    for pair in corners.windows(2) {
        let cross = (pair[1] - pair[0]).perp_dot(point - pair[0]);
        if cross != 0.0 {
            if sign != 0.0 && cross.signum() != sign {
                return false;
            }
            sign = cross.signum();
        }
    }
    true
}

/// How far along the line through `origin` in `direction`, a unit vector,
/// the point nearest to `ray` is. `None` if they are parallel.
fn line_parameter(origin: Vec3, direction: Vec3, ray: Ray3d) -> Option<f32> {
    let ray_direction = *ray.direction;
    let offset = origin - ray.origin;
    let b = direction.dot(ray_direction);
    let denominator = 1.0 - b * b;
    if denominator.abs() < 1e-5 {
        return None;
    }
    let d = direction.dot(offset);
    let e = ray_direction.dot(offset);
    Some((b * e - d) / denominator)
}

/// Finds the handle under the pointer, starts and follows arrow drags, and
/// draws the handles. Runs before the tools, which ignore the pointer while
/// it is on a handle.
#[allow(clippy::too_many_arguments, reason = "Bevy system parameters")]
pub(crate) fn update(
    mut gizmo: ResMut<TransformGizmo>,
    editor: Res<Editor>,
    (mouse, keys): (Res<ButtonInput<MouseButton>>, Res<ButtonInput<KeyCode>>),
    (hover_map, nodes): (Option<Res<HoverMap>>, UiNodes),
    window: Option<Single<&Window, With<PrimaryWindow>>>,
    cameras: Query<(&Camera, &GlobalTransform)>,
    transforms: Query<&GlobalTransform>,
    mut draw: Gizmos<TransformGizmos>,
) {
    gizmo.actions.clear();
    let outline = std::mem::take(&mut gizmo.outline);
    let view = gizmo
        .target
        .filter(|_| !editor.is_busy())
        .and_then(|target| {
            let world = transforms.get(target.world).ok()?;
            let camera = cameras.get(editor.camera()).ok()?;
            Some((target, *world, camera))
        });
    let Some((target, world, (camera, camera_transform))) = view else {
        gizmo.hovered = None;
        gizmo.drag = None;
        return;
    };
    let block_length = world.transform_vector(Vec3::X).length().max(1e-5);
    let distance = camera_transform
        .translation()
        .distance(world.transform_point(target.bounds.center()));
    let size = (distance * SCREEN_SCALE).clamp(0.2, 8.0) / block_length;
    let layout = Layout::new(target.kind, target.bounds, size);
    let to_world = |point: Vec3| world.transform_point(point);
    for [from, to] in outline {
        draw.line(to_world(from), to_world(to), OUTLINE_COLOR);
    }
    let project = |point: Vec3| {
        camera
            .world_to_viewport(camera_transform, to_world(point))
            .ok()
    };
    let cursor = window.and_then(|window| window.cursor_position());
    let ray = cursor.and_then(|cursor| camera.viewport_to_world(camera_transform, cursor).ok());

    // Follow the dragged arrow a block at a time.
    if let Some(drag) = &mut gizmo.drag {
        if !mouse.pressed(MouseButton::Left) {
            gizmo.drag = None;
        } else if let Some(along) =
            ray.and_then(|ray| line_parameter(drag.origin, drag.direction, ray))
        {
            let blocks = (along / drag.block_length - drag.start).round() as i32;
            let Grip::Arrow(axis, _) = drag.grip else {
                unreachable!("only arrows drag");
            };
            // `along` is measured on the positive axis for either arrow.
            let step = blocks - drag.moved;
            if step != 0 {
                drag.moved = blocks;
                let action = GizmoAction::Move(unit(axis).as_ivec3() * step);
                gizmo.actions.push((target.kind, action));
            }
        }
    }

    // The handle nearest the pointer.
    let over_ui = pointer_over_ui(hover_map.as_deref(), &nodes);
    gizmo.hovered = match (gizmo.drag, cursor) {
        (Some(drag), _) => Some(drag.grip),
        (None, Some(cursor)) if !over_ui => {
            let distance = |grip: Grip| -> Option<f32> {
                match grip {
                    Grip::Arrow(axis, sign) => {
                        let (start, end) = layout.arrow(axis, sign);
                        Some(segment_distance(cursor, project(start)?, project(end)?))
                    }
                    Grip::Ring(axis) => {
                        let mut nearest = None::<f32>;
                        for arc in layout.ring(axis) {
                            let points =
                                arc.into_iter().map(project).collect::<Option<Vec<_>>>()?;
                            for pair in points.windows(2) {
                                let distance = segment_distance(cursor, pair[0], pair[1]);
                                nearest = Some(nearest.map_or(distance, |n| n.min(distance)));
                            }
                        }
                        nearest
                    }
                    Grip::Plate(axis) => {
                        let (center, corners) = layout.plate(axis);
                        let corners = corners
                            .into_iter()
                            .map(project)
                            .collect::<Option<Vec<_>>>()?;
                        if inside(cursor, &corners) {
                            Some(0.0)
                        } else {
                            Some(cursor.distance(project(center)?))
                        }
                    }
                }
            };
            layout
                .grips()
                .into_iter()
                .filter_map(|grip| Some((grip, distance(grip)?)))
                .filter(|(_, distance)| *distance <= PICK_DISTANCE)
                // Rings cross the arrows, so where they meet the smaller
                // handle wins.
                .min_by(|a, b| {
                    let ring = |grip: &Grip| matches!(grip, Grip::Ring(_));
                    ring(&a.0).cmp(&ring(&b.0)).then(a.1.total_cmp(&b.1))
                })
                .map(|(grip, _)| grip)
        }
        _ => None,
    };

    // Clicks.
    let reverse = keys.any_pressed([KeyCode::AltLeft, KeyCode::AltRight]);
    if gizmo.drag.is_none()
        && mouse.just_pressed(MouseButton::Left)
        && let Some(grip) = gizmo.hovered
    {
        match grip {
            Grip::Arrow(axis, sign) => {
                let (start, _) = layout.arrow(axis, sign);
                let origin = to_world(start);
                let direction = world.transform_vector(unit(axis)).normalize();
                if let Some(along) = ray.and_then(|ray| line_parameter(origin, direction, ray)) {
                    let world_block = world.transform_vector(unit(axis)).length();
                    gizmo.drag = Some(ArrowDrag {
                        grip,
                        origin,
                        direction,
                        block_length: world_block,
                        start: along / world_block,
                        moved: 0,
                    });
                }
            }
            Grip::Ring(axis) => {
                let turns = if reverse { -1 } else { 1 };
                let action = GizmoAction::Turn(ROTATION_AXES[axis], turns);
                gizmo.actions.push((target.kind, action));
            }
            Grip::Plate(axis) => {
                let action = GizmoAction::Mirror(MIRROR_AXES[axis]);
                gizmo.actions.push((target.kind, action));
            }
        }
    }

    // Draw the handles, the hovered one highlighted.
    for grip in layout.grips() {
        let axis = match grip {
            Grip::Arrow(axis, _) | Grip::Ring(axis) | Grip::Plate(axis) => axis,
        };
        let color = if gizmo.hovered == Some(grip) {
            HOVER_COLOR
        } else {
            AXIS_COLORS[axis]
        };
        match grip {
            Grip::Arrow(axis, sign) => {
                let (start, end) = layout.arrow(axis, sign);
                draw.arrow(to_world(start), to_world(end), color)
                    .with_tip_length(0.45 * layout.size * block_length);
            }
            Grip::Ring(axis) => {
                // The tips show which way a click turns.
                for arc in layout.ring(axis) {
                    for (from, to) in layout.arc_tip(&arc, reverse) {
                        draw.line(to_world(from), to_world(to), color);
                    }
                    draw.linestrip(arc.into_iter().map(to_world), color);
                }
            }
            Grip::Plate(axis) => {
                let (center, corners) = layout.plate(axis);
                draw.linestrip(corners.into_iter().map(to_world), color);
                // A double arrow across the plate, along the mirror axis.
                let reach = unit(axis) * 0.3 * layout.size;
                draw.line(to_world(center - reach), to_world(center + reach), color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use bones_cubed::world::pos::BlockPos;

    use super::*;

    #[test]
    fn mesh_edges_skip_the_diagonals_of_flat_faces() {
        use bones_cubed::block::asset::Block;
        use bones_cubed::block::models::BlockModel;
        use bones_cubed::block::models::cube::CubeProperties;
        use bones_cubed::block::models::culling::Culling;
        use bones_cubed::block::models::face::FaceProperties;
        use bones_cubed::common::mesh::TerrainMesh;

        let face = FaceProperties {
            texture_layer: 0,
            rotation: default(),
        };
        let cube = Block::new(
            "Cube",
            BlockModel::Cube(CubeProperties {
                tileset: Handle::default(),
                top_face: face,
                bottom_face: face,
                north_face: face,
                south_face: face,
                east_face: face,
                west_face: face,
            }),
        );
        let mut mesh = TerrainMesh::new();
        cube.append_mesh(0, Culling::empty(), Vec3::ZERO, &mut mesh);
        let edges = mesh_edges(mesh.positions(), mesh.indices());
        // A cube's 12 edges, each one block long.
        assert_eq!(edges.len(), 12);
        for [from, to] in edges {
            assert!((from.distance(to) - 1.0).abs() < 1e-5, "{from} {to}");
        }
    }

    fn cube() -> BlockBox {
        BlockBox::from_corners(BlockPos(IVec3::ZERO), BlockPos(IVec3::new(3, 1, 1)))
    }

    #[test]
    fn selections_and_pastes_move_turn_and_mirror_on_every_axis() {
        for kind in [GizmoKind::Selection, GizmoKind::Paste] {
            let grips = Layout::new(kind, cube(), 1.0).grips();
            assert_eq!(
                grips
                    .iter()
                    .filter(|grip| matches!(grip, Grip::Arrow(..)))
                    .count(),
                6
            );
            assert_eq!(
                grips
                    .iter()
                    .filter(|grip| matches!(grip, Grip::Ring(..)))
                    .collect::<Vec<_>>(),
                [&Grip::Ring(0), &Grip::Ring(1), &Grip::Ring(2)]
            );
            assert_eq!(
                grips
                    .iter()
                    .filter(|grip| matches!(grip, Grip::Plate(..)))
                    .count(),
                3
            );
        }
    }

    #[test]
    fn blocks_show_only_the_turns_and_mirrors_they_support() {
        let kind = GizmoKind::Block {
            turn: [false, true, false],
            mirror: [true, false, false],
        };
        let grips = Layout::new(kind, BlockBox::single(BlockPos::default()), 1.0).grips();
        assert_eq!(grips, [Grip::Plate(0), Grip::Ring(1)]);
    }

    #[test]
    fn handles_sit_outside_the_box() {
        // Small handles still keep a block's gap from the box.
        let layout = Layout::new(GizmoKind::Paste, cube(), 0.1);
        let (start, end) = layout.arrow(0, 1);
        assert!(start.x >= 4.0 + BUFFER - 1e-5 && end.x > start.x);
        let (start, end) = layout.arrow(0, -1);
        assert!(start.x <= -BUFFER + 1e-5 && end.x < start.x);
        let (center, corners) = layout.plate(1);
        assert!(center.y > end.y.max(2.0));
        assert_eq!(corners.first(), corners.last());
        let ring = layout.ring(1);
        assert_eq!(ring.len(), RING_ARCS);
        let radius = ring[0][0].distance(layout.center);
        assert!(radius >= layout.half.x.hypot(layout.half.z) + BUFFER - 1e-5);
        assert!(
            ring.iter()
                .flatten()
                .all(|point| (point.y - layout.center.y).abs() < 1e-5)
        );
    }

    #[test]
    fn arcs_turn_counterclockwise_from_the_axis_and_tips_follow_them() {
        let layout = Layout::new(GizmoKind::Paste, BlockBox::single(BlockPos::default()), 1.0);
        for axis in 0 .. 3 {
            for arc in layout.ring(axis) {
                // Each step turns positively around the axis.
                let (a, b) = (arc[0] - layout.center, arc[1] - layout.center);
                assert!(a.cross(b).dot(unit(axis)) > 0.0);
                // The tip's lines lead back along the arc.
                let end = arc[arc.len() - 1];
                for (tip, back) in layout.arc_tip(&arc, false) {
                    assert_eq!(tip, end);
                    assert!((back - tip).dot(arc[arc.len() - 2] - end) > 0.0);
                }
                for (tip, back) in layout.arc_tip(&arc, true) {
                    assert_eq!(tip, arc[0]);
                    assert!((back - tip).dot(arc[1] - arc[0]) > 0.0);
                }
            }
        }
    }

    #[test]
    fn block_plates_sit_outside_the_rings() {
        let kind = GizmoKind::Block {
            turn: [true; 3],
            mirror: [true; 3],
        };
        let layout = Layout::new(kind, BlockBox::single(BlockPos::default()), 1.0);
        for axis in 0 .. 3 {
            let (center, _) = layout.plate(axis);
            let reach = center.distance(layout.center);
            assert!((0 .. 3).all(|ring| reach > layout.ring_radius(ring) + 0.3));
        }
    }

    #[test]
    fn segments_measure_the_nearest_point() {
        let (a, b) = (Vec2::ZERO, Vec2::new(10.0, 0.0));
        assert_eq!(segment_distance(Vec2::new(5.0, 3.0), a, b), 3.0);
        assert_eq!(segment_distance(Vec2::new(-4.0, 3.0), a, b), 5.0);
        assert_eq!(segment_distance(Vec2::new(1.0, 1.0), a, a), 2.0_f32.sqrt());
    }

    #[test]
    fn points_inside_a_plate() {
        let square = [
            Vec2::ZERO,
            Vec2::new(4.0, 0.0),
            Vec2::new(4.0, 4.0),
            Vec2::new(0.0, 4.0),
            Vec2::ZERO,
        ];
        assert!(inside(Vec2::new(2.0, 2.0), &square));
        assert!(!inside(Vec2::new(5.0, 2.0), &square));
        let mut reversed = square;
        reversed.reverse();
        assert!(inside(Vec2::new(1.0, 3.0), &reversed));
    }

    #[test]
    fn rays_find_how_far_along_an_arrow_they_pass() {
        // A ray straight down through x = 3 crosses the X axis at 3.
        let ray = Ray3d::new(Vec3::new(3.0, 10.0, 0.0), Dir3::NEG_Y);
        let along = line_parameter(Vec3::ZERO, Vec3::X, ray).unwrap();
        assert!((along - 3.0).abs() < 1e-5);
        // A ray along the line itself gives nothing.
        let parallel = Ray3d::new(Vec3::new(0.0, 1.0, 0.0), Dir3::X);
        assert_eq!(line_parameter(Vec3::ZERO, Vec3::X, parallel), None);
    }

    #[test]
    fn actions_go_to_their_targets() {
        let mut gizmo = TransformGizmo::default();
        let block = GizmoKind::Block {
            turn: [true; 3],
            mirror: [true; 3],
        };
        gizmo
            .actions
            .push((GizmoKind::Paste, GizmoAction::Move(IVec3::X)));
        gizmo.actions.push((block, GizmoAction::Mirror(Axis::Z)));
        assert_eq!(
            gizmo.take_actions(|kind| kind.moves()),
            [GizmoAction::Move(IVec3::X)]
        );
        assert_eq!(
            gizmo.take_actions(|kind| !kind.moves()),
            [GizmoAction::Mirror(Axis::Z)]
        );
        assert!(gizmo.actions.is_empty());
    }
}
