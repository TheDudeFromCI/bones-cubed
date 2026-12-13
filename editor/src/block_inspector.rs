//! One-shot rotation and the in-place block inspector.

use std::sync::{Arc, OnceLock};

use bevy::ecs::system::SystemParam;
use bevy::math::I64Vec3;
use bevy::picking::hover::HoverMap;
use bevy::prelude::*;
use bones_cubed::block::asset::Block;
use bones_cubed::block::models::culling::Culling;
use bones_cubed::block::rotation::{RotationAxis, is_mirrored};
use bones_cubed::common::mesh::TerrainMesh;
use bones_cubed::edit::edit::{Edit, EditContext};
use bones_cubed::edit::queue::EditQueue;
use bones_cubed::edit::shape::{Axis, BlockBox};
use bones_cubed::edit::writer::EditWriter;
use bones_cubed::world::builtin::BuiltinContent;
use bones_cubed::world::chunk::{BChunk, Composition};
use bones_cubed::world::fixed_actor::{FixedActor, FixedActorRotation, FixedActorTypes};
use bones_cubed::world::pack::ContentRegistry;
use bones_cubed::world::picking::PickableWorld;
use bones_cubed::world::pos::{BlockPos, ChunkPos};
use bones_cubed::world::world::BWorld;
use neko_maid::NekoFocus;
use neko_maid::prelude::*;

use crate::clipboard::Clipboard;
use crate::document::Editor;
use crate::layer_slice::LayerSlice;
use crate::shape_tools::ShapeSettings;
use crate::tools::{Tool, Tools, UiNodes, pointer_over_ui};
use crate::transform_gizmo::{GizmoAction, GizmoKind, GizmoTarget, TransformGizmo, mesh_edges};

#[derive(Resource, Default)]
pub(crate) struct Inspector {
    world: Option<Entity>,
    pos: Option<BlockPos>,
    /// The composite part being edited, or `None` to edit the whole cell.
    part: Option<usize>,
    rotation: Option<Arc<OnceLock<&'static str>>>,
}

struct ActorCell {
    entity: Entity,
    anchor: BlockPos,
    marker: Handle<Block>,
    size: UVec3,
    rotation: FixedActorRotation,
}

impl ActorCell {
    fn bounds(&self, rotation: FixedActorRotation) -> Option<BlockBox> {
        let delta = i32::from(rotation.turns()) - i32::from(self.rotation.turns());
        let size = FixedActorRotation::new(delta).size(self.size);
        let max = self.anchor.as_i64vec3() + size.as_i64vec3() - I64Vec3::ONE;
        (!max.cmpgt(I64Vec3::splat(i64::from(i32::MAX))).any())
            .then(|| BlockBox::from_corners(self.anchor, BlockPos(max.as_ivec3())))
    }
}

enum Cell {
    Block(Composition),
    Actor(ActorCell),
}

#[derive(SystemParam)]
pub(crate) struct InspectorCells<'w, 's> {
    chunks: Query<'w, 's, &'static BChunk>,
    actors: Query<'w, 's, (&'static FixedActor, &'static ChildOf)>,
    blocks: Res<'w, Assets<Block>>,
    builtin: Res<'w, BuiltinContent>,
    registry: Res<'w, ContentRegistry>,
    types: Res<'w, FixedActorTypes>,
}

impl InspectorCells<'_, '_> {
    fn at(&self, world: &BWorld, pos: BlockPos) -> Option<Cell> {
        let chunk = self.chunks.get(world.get_chunk(pos.chunk_pos())?).ok()?;
        if let Some(entity) = chunk.get_fixed_actor(pos.local_pos()) {
            let (actor, parent) = self.actors.get(entity).ok()?;
            let chunk = self.chunks.get(parent.parent()).ok()?;
            let anchor = BlockPos(*chunk.pos() * 16 + IVec3::from(actor.pos()));
            return Some(Cell::Actor(ActorCell {
                entity,
                anchor,
                marker: chunk.get_block(actor.pos()).clone(),
                size: actor.size(),
                rotation: actor.rotation(),
            }));
        }
        let (block, state) = chunk.get_block_with_state(pos.local_pos());
        if block == self.builtin.composite() {
            return Some(Cell::Block(chunk.composition(state)?.to_vec()));
        }
        (block != self.builtin.air()).then(|| Cell::Block(vec![(block.clone(), state)]))
    }

    fn name(&self, handle: &Handle<Block>) -> &str {
        self.blocks.get(handle).map_or("Loading block", Block::name)
    }

    fn view(&self, pos: BlockPos, cell: &Cell, inspector: &Inspector) -> Value {
        let (name, pack, basis, parts, shape) = match cell {
            Cell::Block(parts) => {
                let shown = inspector.shown_part(parts);
                let list = Value::list(parts.iter().enumerate().map(|(i, (handle, _))| {
                    Value::dict([
                        ("name", Value::from(self.name(handle))),
                        ("index", Value::from(i as f64)),
                        ("selected", Value::from(shown == Some(i))),
                    ])
                }));
                let Some(index) = shown else {
                    // The whole composite: no part's settings.
                    return Value::dict([
                        ("name", Value::from("Composite block")),
                        ("pack", Value::from(format!("{} parts", parts.len()))),
                        (
                            "pos",
                            Value::from(format!("{}, {}, {}", pos.x, pos.y, pos.z)),
                        ),
                        ("basis", Value::from("")),
                        ("all", Value::from(true)),
                        ("parts", list),
                        ("shape", Value::from("")),
                        ("settings", ShapeSettings::default().values()),
                    ]);
                };
                let Some((handle, state)) = parts.get(index) else {
                    return Value::Null;
                };
                let block = self.blocks.get(handle);
                let up_and_front = block.map_or(String::new(), |block| {
                    let [_, up, front] = block.basis(*state);
                    describe_basis(up, front, is_mirrored(*state))
                });
                let pack = self
                    .registry
                    .id(handle)
                    .map_or("Unregistered", |id| id.pack());
                let parts = if parts.len() > 1 {
                    list
                } else {
                    Value::list::<Value>([])
                };
                (
                    self.name(handle),
                    pack,
                    up_and_front,
                    parts,
                    block.and_then(|block| block.shape(*state)),
                )
            }
            Cell::Actor(actor) => {
                let pack = self
                    .types
                    .actor(&actor.marker)
                    .and_then(|handle| self.registry.id(handle))
                    .map_or("Unregistered", |id| id.pack());
                let front = (actor.rotation.quaternion() * Vec3::Z).round().as_ivec3();
                (
                    self.name(&actor.marker),
                    pack,
                    describe_basis(IVec3::Y, front, false),
                    Value::list::<Value>([]),
                    None,
                )
            }
        };
        let mut settings = ShapeSettings::default();
        if let Some(shape) = shape {
            settings.set(shape);
        }
        Value::dict([
            ("name", Value::from(name)),
            ("pack", Value::from(pack)),
            (
                "pos",
                Value::from(format!("{}, {}, {}", pos.x, pos.y, pos.z)),
            ),
            ("basis", Value::from(basis)),
            ("all", Value::from(false)),
            ("parts", parts),
            (
                "shape",
                Value::from(shape.map_or("", |shape| shape.kind().name())),
            ),
            ("settings", settings.values()),
        ])
    }
}

fn describe_basis(up: IVec3, front: IVec3, mirrored: bool) -> String {
    let direction = |axis| match axis {
        IVec3::X => "East",
        IVec3::NEG_X => "West",
        IVec3::Y => "Up",
        IVec3::NEG_Y => "Down",
        IVec3::Z => "North",
        IVec3::NEG_Z => "South",
        _ => "Unknown",
    };
    let mirror = if mirrored { "  |  Mirrored" } else { "" };
    format!(
        "Facing {}  |  Top {}{mirror}",
        direction(front),
        direction(up)
    )
}

enum Turn {
    Block(BlockPos, RotationAxis, i32),
    Actor(ActorCell, FixedActorRotation),
}

struct Rotate {
    turn: Turn,
    result: Arc<OnceLock<&'static str>>,
}

impl Edit for Rotate {
    fn chunks(&self, _: &EditContext) -> Vec<ChunkPos> {
        match &self.turn {
            Turn::Block(pos, _, _) => vec![pos.chunk_pos()],
            Turn::Actor(actor, rotation) => {
                let mut chunks: Vec<_> = [actor.bounds(actor.rotation), actor.bounds(*rotation)]
                    .into_iter()
                    .flatten()
                    .flat_map(|bounds| bounds.chunks())
                    .collect();
                chunks.sort_unstable_by_key(|chunk| chunk.to_array());
                chunks.dedup();
                chunks
            }
        }
    }

    fn apply(&self, writer: &mut EditWriter) {
        let status = match &self.turn {
            Turn::Block(pos, axis, turns) if writer.rotate_by(*pos, *axis, *turns) => {
                "Rotated block"
            }
            Turn::Block(..) => "This block cannot turn around that axis",
            Turn::Actor(actor, rotation)
                if writer.rotate_fixed_actor(actor.anchor, actor.entity, *rotation) =>
            {
                "Rotated fixed actor"
            }
            Turn::Actor(..) => "Not enough room to rotate",
        };
        let _ = self.result.set(status);
    }
}

struct ChangeParts {
    pos: BlockPos,
    before: Composition,
    after: Composition,
}

impl Edit for ChangeParts {
    fn chunks(&self, _: &EditContext) -> Vec<ChunkPos> {
        vec![self.pos.chunk_pos()]
    }

    fn apply(&self, writer: &mut EditWriter) {
        if writer.parts_at(self.pos).as_ref() == Some(&self.before) {
            writer.set_composite(self.pos, self.after.clone());
        }
    }
}

impl Inspector {
    fn rotate(&mut self, queue: &mut EditQueue, turn: Turn) {
        let result = Arc::new(OnceLock::new());
        queue.push(Rotate {
            turn,
            result: result.clone(),
        });
        self.rotation = Some(result);
    }

    fn close(&mut self) {
        self.pos = None;
        self.part = None;
    }

    /// The part the panel and handles edit: the selected part of a
    /// composite, the only part of an ordinary block, or `None` for a whole
    /// composite.
    fn shown_part(&self, parts: &[(Handle<Block>, u16)]) -> Option<usize> {
        if parts.len() == 1 {
            Some(0)
        } else {
            self.part.filter(|part| *part < parts.len())
        }
    }
}

/// Reads the toolbar and viewport after the ordinary editor tools and
/// clipboard.
#[allow(clippy::too_many_arguments, reason = "Bevy system parameters")]
pub(crate) fn controls(
    mut inspector: ResMut<Inspector>,
    mut editor: ResMut<Editor>,
    tools: Res<Tools>,
    clipboard: Res<Clipboard>,
    slice: Res<LayerSlice>,
    mut events: MessageReader<NekoEvent>,
    (mouse, keys, focus): (
        Res<ButtonInput<MouseButton>>,
        Res<ButtonInput<KeyCode>>,
        Res<NekoFocus>,
    ),
    (hover_map, nodes): (Option<Res<HoverMap>>, UiNodes),
    mut worlds: Query<(&BWorld, &PickableWorld, &mut EditQueue)>,
    cells: InspectorCells,
    mut toolbar: Option<Single<&mut NekoUITree>>,
    mut gizmo: ResMut<TransformGizmo>,
) {
    let root = editor.edit_world().filter(|_| !editor.is_busy());
    if root != inspector.world {
        inspector.world = root;
        inspector.close();
        inspector.rotation = None;
    }
    if let Some(status) = inspector.rotation.as_ref().and_then(|result| result.get()) {
        editor.status = (*status).into();
        inspector.rotation = None;
    }
    let mut show = |value: Value| {
        if let Some(tree) = toolbar.as_mut() {
            tree.set_var("block-inspector", value);
        }
    };
    let Some((world, pick, mut queue)) =
        root.and_then(|root| worlds.get_mut(root).ok()).filter(|_| {
            tools.tool == Tool::EditBlock && !clipboard.is_pasting() && root == editor.idle_world()
        })
    else {
        inspector.close();
        events.clear();
        show(Value::Null);
        return;
    };

    let outside_slice = |y| slice.max_y().is_some_and(|max| y > max);
    if focus.entity.is_none() && keys.just_pressed(KeyCode::Escape) {
        inspector.close();
    }
    if mouse.just_pressed(MouseButton::Left)
        && !pointer_over_ui(hover_map.as_deref(), &nodes)
        && !gizmo.captures_pointer()
    {
        let hit = pick.hovered.filter(|hit| !outside_slice(hit.pos.y));
        if tools.tool == Tool::EditBlock {
            inspector.part = None;
            inspector.pos = hit.and_then(|hit| match cells.at(world, hit.pos)? {
                Cell::Block(_) => Some(hit.pos),
                Cell::Actor(actor) => Some(actor.anchor),
            });
        }
    }

    if tools.tool == Tool::EditBlock
        && let Some(pos) = inspector.pos
        && !outside_slice(pos.y)
        && let Some(cell) = cells.at(world, pos)
    {
        if let Cell::Block(parts) = &cell {
            inspector.part = inspector.part.filter(|part| *part < parts.len());
        }
        for event in events.read() {
            let Some(name) = event.value.get("name").and_then(Value::as_str) else {
                continue;
            };
            let Some(value) = event.value.get("value") else {
                continue;
            };
            let index = value
                .as_f64()
                .filter(|n| n.is_finite() && *n >= 0.0 && n.fract() == 0.0)
                .map(|n| n as usize);
            if name == "inspect-part" {
                if let Cell::Block(parts) = &cell {
                    if value.as_str() == Some("all") {
                        inspector.part = None;
                    } else if let Some(index) = index.filter(|i| *i < parts.len()) {
                        inspector.part = Some(index);
                    }
                }
                continue;
            }
            if !queue.is_idle() {
                continue;
            }
            match &cell {
                Cell::Block(parts) => {
                    let shown = inspector.shown_part(parts);
                    if let Some(after) =
                        change_parts(&cells.blocks, parts, shown, name, value, index)
                    {
                        // Keep the same part selected after a removal or move.
                        if name == "inspect-remove"
                            && let (Some(part), Some(removed)) = (inspector.part, index)
                        {
                            inspector.part = match part.cmp(&removed) {
                                std::cmp::Ordering::Less => Some(part),
                                std::cmp::Ordering::Equal => None,
                                std::cmp::Ordering::Greater => Some(part - 1),
                            };
                        }
                        if let Some((index, other)) = moved(name, index, parts.len()) {
                            inspector.part = inspector.part.map(|part| match part {
                                part if part == index => other,
                                part if part == other => index,
                                part => part,
                            });
                        }
                        queue.push(ChangeParts {
                            pos,
                            before: parts.clone(),
                            after,
                        });
                    }
                }
                Cell::Actor(_) => {}
            }
        }

        // The rings and mirror plates around the block.
        for action in gizmo.take_actions(|kind| matches!(kind, GizmoKind::Block { .. })) {
            if !queue.is_idle() {
                continue;
            }
            match (action, &cell) {
                (GizmoAction::Turn(axis, turns), Cell::Block(parts)) => {
                    match inspector.part.filter(|_| parts.len() > 1) {
                        Some(part) => {
                            let after = change_part(parts, part, |handle, state| {
                                cells.blocks.get(handle).map_or(state, |block| {
                                    block.rotate_around_by(state, axis, turns)
                                })
                            });
                            push_or(
                                &mut queue,
                                &mut editor,
                                pos,
                                parts,
                                after,
                                || "This part cannot turn around that axis",
                            );
                        }
                        None => inspector.rotate(&mut queue, Turn::Block(pos, axis, turns)),
                    }
                }
                (GizmoAction::Turn(RotationAxis::Y, turns), Cell::Actor(_)) => {
                    if let Some(Cell::Actor(actor)) = cells.at(world, pos) {
                        rotate_actor(
                            &mut inspector,
                            &mut queue,
                            &mut editor,
                            actor,
                            -turns,
                            outside_slice,
                        );
                    }
                }
                (GizmoAction::Mirror(axis), Cell::Block(parts)) => {
                    let normal = match axis {
                        Axis::X => RotationAxis::X,
                        Axis::Y => RotationAxis::Y,
                        Axis::Z => RotationAxis::Z,
                    };
                    let mirror = |handle: &Handle<Block>, state| {
                        cells
                            .blocks
                            .get(handle)
                            .map_or(state, |block| block.mirror(state, normal))
                    };
                    let after = match inspector.part.filter(|_| parts.len() > 1) {
                        Some(part) => change_part(parts, part, mirror),
                        None => parts
                            .iter()
                            .map(|(handle, state)| (handle.clone(), mirror(handle, *state)))
                            .collect(),
                    };
                    push_or(
                        &mut queue,
                        &mut editor,
                        pos,
                        parts,
                        after,
                        || "This block cannot be mirrored that way",
                    );
                }
                _ => {}
            }
        }
        if let Some(root) = root {
            let (bounds, kind) = gizmo_target(&cells.blocks, pos, &cell, inspector.part);
            gizmo.set_target(Some(GizmoTarget {
                world: root,
                bounds,
                kind,
            }));
            // Outline the composite part being edited.
            if let Cell::Block(parts) = &cell
                && parts.len() > 1
                && let Some((handle, state)) = inspector.part.and_then(|part| parts.get(part))
                && let Some(block) = cells.blocks.get(handle)
            {
                let mut mesh = TerrainMesh::new();
                block.append_mesh(*state, Culling::empty(), pos.as_vec3(), &mut mesh);
                gizmo.set_outline(mesh_edges(mesh.positions(), mesh.indices()));
            }
        }
        show(cells.view(pos, &cell, &inspector));
    } else {
        inspector.close();
        events.clear();
        show(Value::Null);
    }
}

/// The box and handles of the inspected cell: rings for the axes a block
/// turns around and plates for the axes it mirrors along. Fixed actors turn
/// around Y and do not mirror.
fn gizmo_target(
    blocks: &Assets<Block>,
    pos: BlockPos,
    cell: &Cell,
    part: Option<usize>,
) -> (BlockBox, GizmoKind) {
    const AXES: [RotationAxis; 3] = [RotationAxis::X, RotationAxis::Y, RotationAxis::Z];
    match cell {
        Cell::Block(parts) => {
            // A selected part shows only its own handles.
            let parts = match part.and_then(|part| parts.get(part)) {
                Some(part) => std::slice::from_ref(part),
                None => parts.as_slice(),
            };
            let any = |changes: &dyn Fn(&Block, u16, RotationAxis) -> bool| {
                AXES.map(|axis| {
                    parts.iter().any(|(handle, state)| {
                        blocks
                            .get(handle)
                            .is_some_and(|block| changes(block, *state, axis))
                    })
                })
            };
            let kind = GizmoKind::Block {
                turn: any(&|block, state, axis| block.rotate_around(state, axis) != state),
                mirror: any(&|block, state, axis| block.mirror(state, axis) != state),
            };
            (BlockBox::single(pos), kind)
        }
        Cell::Actor(actor) => {
            let kind = GizmoKind::Block {
                turn: [false, true, false],
                mirror: [false; 3],
            };
            let bounds = actor
                .bounds(actor.rotation)
                .unwrap_or_else(|| BlockBox::single(pos));
            (bounds, kind)
        }
    }
}

fn rotate_actor(
    inspector: &mut Inspector,
    queue: &mut EditQueue,
    editor: &mut Editor,
    actor: ActorCell,
    turns: i32,
    outside_slice: impl Fn(i32) -> bool,
) {
    let rotation = actor.rotation.then(FixedActorRotation::new(turns));
    let Some(bounds) = actor.bounds(rotation) else {
        editor.status = "Not enough room to rotate".into();
        return;
    };
    if outside_slice(bounds.max().y) {
        editor.status = "Cannot rotate a fixed actor above Layer Slice".into();
        return;
    }
    inspector.rotate(queue, Turn::Actor(actor, rotation));
}

fn change_parts(
    blocks: &Assets<Block>,
    parts: &[(Handle<Block>, u16)],
    selected: Option<usize>,
    name: &str,
    value: &Value,
    index: Option<usize>,
) -> Option<Composition> {
    if name == "inspect-remove" {
        let index = index.filter(|index| *index < parts.len() && parts.len() > 1)?;
        let mut after = parts.to_vec();
        after.remove(index);
        return Some(after);
    }
    if let Some((index, other)) = moved(name, index, parts.len()) {
        let mut after = parts.to_vec();
        after.swap(index, other);
        return Some(after);
    }
    let selected = selected?;
    let (handle, state) = parts.get(selected)?;
    let block = blocks.get(handle)?;
    let setting = name.strip_prefix("inspect-")?;
    let shape = block.shape(*state)?;
    if !setting.starts_with(shape.kind().name()) {
        return None;
    }
    let mut settings = ShapeSettings::default();
    settings.set(shape);
    if !settings.apply(setting, value) {
        return None;
    }
    let changed = settings.properties(shape.kind()).apply(*state);
    if changed == *state {
        return None;
    }
    let mut after = parts.to_vec();
    after[selected].1 = changed;
    Some(after)
}

/// The part `index` moves to and from, for the buttons that move a part
/// earlier or later in the composite. Later parts draw over earlier ones.
fn moved(name: &str, index: Option<usize>, len: usize) -> Option<(usize, usize)> {
    let index = index.filter(|index| *index < len)?;
    let other = match name {
        "inspect-up" => index.checked_sub(1)?,
        "inspect-down" => Some(index + 1).filter(|other| *other < len)?,
        _ => return None,
    };
    Some((index, other))
}

/// `parts` with the state of one part changed.
fn change_part(
    parts: &[(Handle<Block>, u16)],
    part: usize,
    change: impl Fn(&Handle<Block>, u16) -> u16,
) -> Composition {
    let mut after = parts.to_vec();
    if let Some((handle, state)) = after.get_mut(part) {
        *state = change(handle, *state);
    }
    after
}

/// Queues the change from `parts` to `after`, or shows `unchanged` if
/// there is none.
fn push_or(
    queue: &mut EditQueue,
    editor: &mut Editor,
    pos: BlockPos,
    parts: &Composition,
    after: Composition,
    unchanged: impl FnOnce() -> &'static str,
) {
    if after == *parts {
        editor.status = unchanged().into();
    } else {
        queue.push(ChangeParts {
            pos,
            before: parts.clone(),
            after,
        });
    }
}
