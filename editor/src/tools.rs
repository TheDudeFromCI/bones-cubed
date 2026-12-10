//! Editing tools: place, erase, pick, flood fill, lines and shapes, with
//! undo and redo.

use std::sync::Arc;

use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::picking::hover::HoverMap;
use bevy::prelude::*;
use bevy_panorbit_camera::PanOrbitCamera;
use bones_cubed::block::asset::Block;
use bones_cubed::block::rotation::{BlockRotation, MIRRORED, RotationAxis};
use bones_cubed::block::shape::{ShapeKind, ShapeProperties};
use bones_cubed::edit::edit::{
    AddToComposite,
    Edit,
    EditContext,
    PlaceFixedActor,
    RegionModify,
    RemoveFixedActor,
    RotateBlock,
    SetBlock,
};
use bones_cubed::edit::filter::SingleBlock;
use bones_cubed::edit::gizmos::{ShapePreview, ThickOutline};
use bones_cubed::edit::queue::{EditEvent, EditId, EditQueue};
use bones_cubed::edit::shape::{BlockBox, Cone, Cuboid, Cylinder, Hollow, Shape, Sphere, Walls};
use bones_cubed::edit::writer::EditWriter;
use bones_cubed::world::builtin::BuiltinContent;
use bones_cubed::world::chunk::{BChunk, Composition};
use bones_cubed::world::fixed_actor::{FixedActor, FixedActorRotation, FixedActorTypes};
use bones_cubed::world::picking::{HoveredBlock, PickableChunk, PickableWorld};
use bones_cubed::world::pos::{BlockPos, ChunkPos};
use bones_cubed::world::world::BWorld;
use neko_maid::NekoFocus;
use neko_maid::prelude::*;

use crate::actions::{FloodFill, Line, MAX_LINE_THICKNESS, flood_bounds};
use crate::bookmarks::{Bookmark, Bookmarks};
use crate::clipboard::Clipboard;
use crate::document::Editor;
use crate::ghost::{GhostModel, GhostTarget};
use crate::layer_slice::LayerSlice;
use crate::palette::{Palette, PaletteEntry};
use crate::preview_volume::{ERASE_COLOR, PreviewVolume, SELECT_COLOR};
use crate::shape_tools::ShapeSettings;
use crate::transform_gizmo::TransformGizmo;

/// Pixels of a touchpad scroll that make one step of shape height.
const PIXELS_PER_STEP: f32 = 40.0;

/// Outside a selection, a flood fill reaches this many blocks from where it
/// starts along each axis.
pub(crate) const FLOOD_RADIUS: i32 = 32;

const PLACE_COLOR: Color = Color::srgb(0.95, 0.95, 0.95);
const PICK_COLOR: Color = Color::srgb(1.0, 0.85, 0.3);
pub(crate) const INVALID_COLOR: Color = Color::srgb(1.0, 0.1, 0.1);
const SLICE_EDIT_ERROR: &str = "Cannot edit blocks above Layer Slice";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ToolMode {
    #[default]
    Place,
    Erase,
    Paint,
    Select,
}

impl ToolMode {
    const OPTIONS: [(Self, &str, KeyCode); 4] = [
        (Self::Place, "place", KeyCode::KeyB),
        (Self::Erase, "erase", KeyCode::KeyE),
        (Self::Paint, "paint", KeyCode::KeyP),
        (Self::Select, "select", KeyCode::KeyM),
    ];

    fn name(self) -> &'static str {
        Self::OPTIONS
            .into_iter()
            .find(|(mode, ..)| *mode == self)
            .unwrap()
            .1
    }

    fn parse(name: &str) -> Option<Self> {
        Self::OPTIONS
            .into_iter()
            .find_map(|(mode, label, _)| (label == name).then_some(mode))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Brush {
    #[default]
    Cuboid,
    Sphere,
    Cylinder,
    Cone,
    Line,
}

impl Brush {
    const ALL: [Self; 5] = [
        Self::Cuboid,
        Self::Sphere,
        Self::Cylinder,
        Self::Cone,
        Self::Line,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Cuboid => "cuboid",
            Self::Sphere => "sphere",
            Self::Cylinder => "cylinder",
            Self::Cone => "cone",
            Self::Line => "line",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|brush| brush.name() == name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Tool {
    #[default]
    Brush,
    Pick,
    Flood,
    Chunk,
    Slab,
    Ramp,
    Edge,
    Corner,
    Stairs,
    /// Adds blocks to a cell that already holds some.
    Composite,
    Rotate,
    EditBlock,
}

impl Tool {
    const ONE_SHOTS: [Self; 11] = [
        Self::Pick,
        Self::Flood,
        Self::Chunk,
        Self::Slab,
        Self::Ramp,
        Self::Edge,
        Self::Corner,
        Self::Stairs,
        Self::Composite,
        Self::Rotate,
        Self::EditBlock,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Brush => "brush",
            Self::Pick => "pick",
            Self::Flood => "flood-fill",
            Self::Chunk => "chunk",
            Self::Slab => "slab",
            Self::Ramp => "ramp",
            Self::Edge => "edge",
            Self::Corner => "corner",
            Self::Stairs => "stairs",
            Self::Composite => "composite",
            Self::Rotate => "rotate-block",
            Self::EditBlock => "edit-block",
        }
    }

    /// The shape a shape block tool places.
    pub fn shape_kind(self) -> Option<ShapeKind> {
        Some(match self {
            Self::Slab => ShapeKind::Slab,
            Self::Ramp => ShapeKind::Ramp,
            Self::Edge => ShapeKind::Edge,
            Self::Corner => ShapeKind::Corner,
            Self::Stairs => ShapeKind::Stairs,
            _ => return None,
        })
    }

    /// The tool that places a shape.
    fn for_shape(kind: ShapeKind) -> Self {
        match kind {
            ShapeKind::Slab => Self::Slab,
            ShapeKind::Ramp => Self::Ramp,
            ShapeKind::Edge => Self::Edge,
            ShapeKind::Corner => Self::Corner,
            ShapeKind::Stairs => Self::Stairs,
        }
    }

    fn parse(name: &str) -> Option<Self> {
        Self::ONE_SHOTS.into_iter().find(|tool| tool.name() == name)
    }
}

/// Which blocks of a shape a shape tool fills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ShapeMode {
    #[default]
    Fill,
    /// A one block thick surface.
    Hollow,
    /// One block thick sides, open at the top and bottom.
    Walls,
}

impl ShapeMode {
    const ALL: [Self; 3] = [Self::Fill, Self::Hollow, Self::Walls];

    pub fn name(self) -> &'static str {
        match self {
            Self::Fill => "fill",
            Self::Hollow => "hollow",
            Self::Walls => "walls",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }
}

/// The chosen tool and its settings.
#[derive(Resource, Debug, Clone, PartialEq)]
pub(crate) struct Tools {
    pub tool: Tool,
    pub mode: ToolMode,
    pub brush: Brush,
    pub shape_mode: ShapeMode,
    /// How many blocks thick the line tool draws.
    pub thickness: u32,
    /// What the shape block tools place.
    pub shapes: ShapeSettings,
    actor_rotation: FixedActorRotation,
    picked: Option<Picked>,
}

#[derive(Debug, Clone, PartialEq)]
enum Picked {
    Block {
        id: AssetId<Block>,
        state: u16,
        previous_shape: Option<ShapeProperties>,
    },
    Actor,
    Composite(Composition),
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            tool: Tool::Brush,
            mode: ToolMode::Place,
            brush: Brush::Cuboid,
            shape_mode: ShapeMode::Fill,
            thickness: 1,
            shapes: ShapeSettings::default(),
            actor_rotation: FixedActorRotation::None,
            picked: None,
        }
    }
}

impl Tools {
    fn select_mode(&mut self, mode: ToolMode) {
        self.tool = Tool::Brush;
        self.mode = mode;
    }

    fn active_brush(&self) -> Brush {
        if self.mode == ToolMode::Select {
            Brush::Cuboid
        } else {
            self.brush
        }
    }

    fn is_placing(&self) -> bool {
        self.tool == Tool::Brush && self.mode == ToolMode::Place
    }

    fn picked_state(&self, entry: &PaletteEntry) -> Option<u16> {
        match self.picked {
            Some(Picked::Block { id, state, .. }) if id == entry.block.id() => Some(state),
            _ => None,
        }
    }

    fn clear_pick(&mut self) {
        match self.picked.take() {
            Some(Picked::Block {
                previous_shape: Some(previous),
                ..
            }) => self.shapes.set(previous),
            Some(Picked::Actor) => self.actor_rotation = FixedActorRotation::None,
            _ => {}
        }
    }

    /// Picks `state` of `block`, as the Pick tool does: Place, or the
    /// shape's tool with the state's shape settings.
    fn pick_state(&mut self, block: AssetId<Block>, state: u16, asset: Option<&Block>) {
        let shape = asset.and_then(|asset| asset.shape(state));
        self.picked = Some(Picked::Block {
            id: block,
            state,
            previous_shape: shape.map(|shape| self.shapes.properties(shape.kind())),
        });
        self.select_mode(ToolMode::Place);
        if let Some(properties) = shape {
            self.shapes.set(properties);
            self.tool = Tool::for_shape(properties.kind());
        }
    }

    /// The selected palette entry and the state the tools place it with,
    /// to bookmark. `None` without a selection, or in a schematic's markers
    /// layer.
    pub(crate) fn bookmark(&self, palette: &Palette, blocks: &Assets<Block>) -> Option<Bookmark> {
        if palette.is_swapped() {
            return None;
        }
        if let Some(Picked::Composite(parts)) = &self.picked {
            return Some(Bookmark::Composite(parts.clone()));
        }
        let entry = palette.selected()?;
        if entry.fixed {
            return Some(Bookmark::Actor {
                block: entry.block.clone(),
                rotation: self.actor_rotation,
            });
        }
        let state = self.picked_state(entry);
        // The shape tools' settings, when the chosen tool shapes this block.
        let shape = self
            .tool
            .shape_kind()
            .filter(|kind| {
                state.is_none()
                    && blocks
                        .get(&entry.block)
                        .and_then(Block::shape_kind)
                        .is_some_and(|block| block == *kind)
            })
            .map(|kind| self.shapes.properties(kind));
        Some(Bookmark::Block {
            block: entry.block.clone(),
            state,
            shape,
        })
    }

    /// Selects a bookmark's block and state again. Returns an error if its
    /// block is no longer in the palette.
    pub(crate) fn restore(
        &mut self,
        bookmark: &Bookmark,
        palette: &mut Palette,
        blocks: &Assets<Block>,
    ) -> Result<(), &'static str> {
        const MISSING: &str = "The bookmarked block is not in the palette";
        if palette.is_swapped() {
            return Err("Bookmarks are not available in the markers layer");
        }
        match bookmark {
            Bookmark::Composite(parts) => {
                self.clear_pick();
                self.picked = Some(Picked::Composite(parts.clone()));
                self.select_mode(ToolMode::Place);
                palette.selected = None;
            }
            Bookmark::Actor { block, rotation } => {
                palette.select_block(block).ok_or(MISSING)?;
                self.clear_pick();
                self.actor_rotation = *rotation;
                self.picked = Some(Picked::Actor);
                self.select_mode(ToolMode::Place);
            }
            Bookmark::Block {
                block,
                state,
                shape,
            } => {
                palette.select_block(block).ok_or(MISSING)?;
                self.clear_pick();
                match (state, shape) {
                    (Some(state), _) => self.pick_state(block.id(), *state, blocks.get(block)),
                    (None, Some(shape)) => {
                        self.shapes.set(*shape);
                        self.tool = Tool::for_shape(shape.kind());
                    }
                    (None, None) => {
                        if self.tool == Tool::Pick || self.tool.shape_kind().is_some() {
                            self.select_mode(ToolMode::Place);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Makes lines `steps` blocks thicker, or thinner if negative, from 1
    /// to [`MAX_LINE_THICKNESS`]. Returns whether the thickness changed.
    fn thicken(&mut self, steps: i32) -> bool {
        let thickness = (self.thickness as i32 + steps).clamp(1, MAX_LINE_THICKNESS as i32) as u32;
        let changed = thickness != self.thickness;
        self.thickness = thickness;
        changed
    }

    /// Applies a `{ name, value }` event from the toolbar. Returns whether
    /// it was one of the tool settings.
    fn apply(&mut self, name: &str, value: &Value) -> bool {
        match name {
            "tool" => {
                if let Some(tool) = value.as_str().and_then(Tool::parse) {
                    self.tool = tool;
                }
            }
            "tool-mode" => {
                if let Some(mode) = value.as_str().and_then(ToolMode::parse) {
                    self.select_mode(mode);
                }
            }
            "brush" => {
                if let Some(brush) = value.as_str().and_then(Brush::parse)
                    && (self.mode != ToolMode::Select || brush == Brush::Cuboid)
                {
                    self.tool = Tool::Brush;
                    if self.mode != ToolMode::Select {
                        self.brush = brush;
                    }
                }
            }
            "shape-mode" => {
                if let Some(mode) = value.as_str().and_then(ShapeMode::parse) {
                    self.shape_mode = mode;
                }
            }
            "actor-rotation" => {
                let turn = match value.as_str() {
                    Some("left") => FixedActorRotation::Left,
                    Some("right") => FixedActorRotation::Right,
                    _ => return self.shapes.apply(name, value),
                };
                self.actor_rotation = self.actor_rotation.then(turn);
            }
            _ => return self.shapes.apply(name, value),
        }
        true
    }

    fn show(&self, tree: &mut NekoUITree) {
        tree.set_var("tool", self.tool.name());
        tree.set_var("tool-mode", self.mode.name());
        tree.set_var("brush", self.active_brush().name());
        tree.set_var("shape-mode", self.shape_mode.name());
        tree.set_var("shape-settings", self.shapes.values());
    }
}

/// The box a shape fills when dragged from `anchor` to `end`, raised or
/// lowered by `extra` blocks: a positive `extra` raises its top, a negative
/// one lowers its bottom.
pub(crate) fn shape_bounds(anchor: BlockPos, end: BlockPos, extra: i32) -> BlockBox {
    let area = BlockBox::from_corners(anchor, end);
    let (mut min, mut max) = (area.min(), area.max());
    if extra >= 0 {
        max.y += extra;
    } else {
        min.y += extra;
    }
    BlockBox::from_corners(min, max)
}

/// The shape of a brush other than Line, which uses the drag endpoints.
fn brush_shape(brush: Brush, mode: ShapeMode, bounds: BlockBox) -> Box<dyn Shape> {
    fn with_mode<S: Shape>(shape: S, mode: ShapeMode) -> Box<dyn Shape> {
        match mode {
            ShapeMode::Fill => Box::new(shape),
            ShapeMode::Hollow => Box::new(Hollow {
                shape,
                thickness: 1,
            }),
            ShapeMode::Walls => Box::new(Walls {
                shape,
                thickness: 1,
            }),
        }
    }
    let axis = default();
    match brush {
        Brush::Cuboid => with_mode(Cuboid(bounds), mode),
        Brush::Sphere => with_mode(Sphere(bounds), mode),
        Brush::Cylinder => with_mode(Cylinder { bounds, axis }, mode),
        Brush::Cone => with_mode(
            Cone {
                bounds,
                axis,
                tip_positive: true,
            },
            mode,
        ),
        Brush::Line => unreachable!("line uses the drag endpoints"),
    }
}

/// Writes a picked state or composition, or paints occupied cells in a brush.
/// The edit writer records the results for undo and protects fixed actors.
struct BrushEdit {
    shape: Box<dyn Shape>,
    fill: BrushFill,
}

enum BrushFill {
    State(Handle<Block>, u16),
    Composite(Composition),
    Paint {
        block: Handle<Block>,
        air: Handle<Block>,
    },
}

impl BrushEdit {
    fn cells(&self, chunk: ChunkPos) -> impl Iterator<Item = BlockPos> + '_ {
        self.shape
            .bounds()
            .intersect_chunk(chunk)
            .into_iter()
            .flat_map(|bounds| bounds.blocks())
            .filter(|pos| self.shape.contains(*pos))
    }
}

impl Edit for BrushEdit {
    fn chunks(&self, _: &EditContext) -> Vec<ChunkPos> {
        self.shape
            .bounds()
            .chunks()
            .filter(|chunk| self.cells(*chunk).next().is_some())
            .collect()
    }

    fn apply(&self, writer: &mut EditWriter) {
        for chunk in self.shape.bounds().chunks() {
            for pos in self.cells(chunk) {
                match &self.fill {
                    BrushFill::State(block, state) => {
                        writer.set_block_with_state(pos, block, *state);
                    }
                    BrushFill::Composite(parts) => {
                        writer.set_composite(pos, parts.clone());
                    }
                    BrushFill::Paint { block, air } => {
                        if let Some((current, state)) = writer.get_block_with_state(pos)
                            && current != *air
                            && current != *block
                        {
                            // Paint transfers orientation, not model-specific
                            // shape bits.
                            let state =
                                match (writer.block_asset(&current), writer.block_asset(block)) {
                                    (Some(from), Some(to)) => paint_orientation(from, state, to),
                                    _ => 0,
                                };
                            writer.set_block_with_state(pos, block, state);
                        }
                    }
                }
            }
        }
    }
}

fn paint_orientation(from: &Block, state: u16, to: &Block) -> u16 {
    if to.rotation() == BlockRotation::Fixed {
        return 0;
    }
    let basis = from.basis(state);
    let start = state & MIRRORED;
    let mut candidate = start;
    loop {
        if to.basis(candidate) == basis {
            return candidate;
        }
        candidate = to.rotate(candidate);
        if candidate == start {
            return 0;
        }
    }
}

/// The block under the pointer.
#[derive(Debug, Clone, Copy)]
struct Hover {
    hit: HoveredBlock,
    /// The tools act on the hit cell itself, as when marking a schematic's
    /// blocks.
    inside: bool,
}

/// The cell a tool acts on: the hovered block when erasing or picking, the
/// empty cell in front of it otherwise.
fn target(hovered: Hover, erase: bool) -> BlockPos {
    if erase || hovered.inside {
        hovered.hit.pos
    } else {
        hovered.hit.pos.shift(hovered.hit.face)
    }
}

/// What the mouse wheel changes while dragging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wheel {
    /// The height of a shape, or of a line's far end.
    Height,
    /// The height of both ends of a line.
    BothEnds,
}

/// A shape being dragged out.
#[derive(Clone)]
struct Drag {
    anchor: BlockPos,
    end: BlockPos,
    mode: ToolMode,
    /// Blocks added above (positive) or below (negative) the dragged area
    /// with the mouse wheel.
    extra: i32,
    /// Blocks both ends of a line are raised (positive) or lowered
    /// (negative) by.
    lift: i32,
    /// How many blocks thick a line is.
    thickness: u32,
    /// Scrolled lines not yet turned into a step.
    scroll: f32,
    /// The line for the drag as it is, kept while it does not change.
    line: Option<Line>,
}

impl Drag {
    fn new(pos: BlockPos, mode: ToolMode) -> Self {
        Self {
            anchor: pos,
            end: pos,
            mode,
            extra: 0,
            lift: 0,
            thickness: 1,
            scroll: 0.0,
            line: None,
        }
    }

    /// Sets how many blocks thick a line is.
    fn set_thickness(&mut self, thickness: u32) {
        if thickness != self.thickness {
            self.thickness = thickness;
            self.line = None;
        }
    }

    /// Moves the end of the drag. Returns whether it moved.
    fn set_end(&mut self, end: BlockPos) -> bool {
        let moved = end != self.end;
        if moved {
            self.end = end;
            self.line = None;
        }
        moved
    }

    /// Adds scrolled lines. For [`Wheel::Height`], each whole line raises
    /// the top by one block, or, scrolling down, lowers it back to the
    /// dragged area and then lowers the bottom. Returns whether the shape
    /// changed.
    fn scroll(&mut self, lines: f32, wheel: Wheel) -> bool {
        self.scroll += lines;
        let steps = self.scroll.trunc();
        self.scroll -= steps;
        let steps = steps as i32;
        if steps == 0 {
            return false;
        }
        match wheel {
            Wheel::Height => self.extra += steps,
            Wheel::BothEnds => self.lift += steps,
        }
        self.line = None;
        true
    }

    fn bounds(&self) -> BlockBox {
        shape_bounds(self.anchor, self.end, self.extra)
    }

    /// Whether the drag is only a click: it ends where it started, and the
    /// wheel did not move either end.
    fn is_click(&self) -> bool {
        self.end == self.anchor && self.extra == 0 && self.lift == 0
    }

    /// The far end of the line for this drag.
    fn line_end(&self) -> BlockPos {
        BlockPos(*self.end + IVec3::Y * (self.lift + self.extra))
    }

    /// The line for this drag: from where it started to where it ends,
    /// with both ends lifted and the far end raised or lowered with the
    /// wheel, at the line tool's thickness.
    fn line(&mut self) -> Line {
        let end = self.line_end();
        self.line
            .get_or_insert_with(|| {
                let lift = IVec3::Y * self.lift;
                Line::new(BlockPos(*self.anchor + lift), end, self.thickness)
            })
            .clone()
    }

    /// The cells the brush covers for this drag.
    fn shape(&mut self, brush: Brush, mode: ShapeMode) -> Box<dyn Shape> {
        match brush {
            Brush::Line => Box::new(self.line()),
            brush => brush_shape(brush, mode, self.bounds()),
        }
    }

    /// The size of the drag, for the status bar.
    fn describe(&mut self, brush: Brush) -> String {
        if brush == Brush::Line {
            let blocks = self.line().len();
            format!("Line of {blocks} blocks, {} thick", self.thickness)
        } else {
            let size = self.bounds().size();
            format!("{} x {} x {} blocks", size.x, size.y, size.z)
        }
    }
}

#[derive(Default)]
pub(crate) struct ToolState {
    active: (Tool, ToolMode, Brush, ShapeMode),
    drag: Option<Drag>,
    preview: Option<Entity>,
    /// The latest flood fill, to report how many blocks it changed.
    flood: Option<EditId>,
    /// The latest edit, if it is a line, which a click continues.
    last_line: Option<LastLine>,
}

/// A line a click can continue: the latest edit of its world.
struct LastLine {
    world: Entity,
    /// Where the next segment starts.
    end: BlockPos,
    /// The segments queued but not applied yet. Any other edit that applies
    /// means the latest edit is no longer a line.
    pending: Vec<EditId>,
    /// The segment a click would add, kept while it does not change.
    next: Option<(BlockPos, u32, Line)>,
}

impl LastLine {
    fn new(world: Entity, end: BlockPos, id: EditId) -> Self {
        Self {
            world,
            end,
            pending: vec![id],
            next: None,
        }
    }

    /// The segment from the end of the line to `to`.
    fn segment(&mut self, to: BlockPos, thickness: u32) -> Line {
        match &self.next {
            Some((pos, size, line)) if *pos == to && *size == thickness => line.clone(),
            _ => {
                let line = Line::new(self.end, to, thickness);
                self.next = Some((to, thickness, line.clone()));
                line
            }
        }
    }

    /// Notes a finished edit, undo or redo. Returns whether the latest
    /// edit is still this line.
    fn follow(&mut self, event: &EditEvent) -> bool {
        match event {
            EditEvent::Applied(id, _) => {
                let len = self.pending.len();
                self.pending.retain(|pending| pending != id);
                self.pending.len() < len
            }
            _ => false,
        }
    }
}

/// Handles the tool and palette events of the toolbar.
pub(crate) fn tool_events(
    mut events: MessageReader<NekoEvent>,
    mut tools: ResMut<Tools>,
    mut palette: ResMut<Palette>,
) {
    for event in events.read() {
        let (Some(name), Some(value)) = (event.value.get("name"), event.value.get("value")) else {
            continue;
        };
        let Some(name) = name.as_str() else {
            continue;
        };
        if tools.apply(name, value) {
            continue;
        }
        match name {
            "search" => palette.search = value.as_str().unwrap_or_default().to_owned(),
            "palette" => {
                if let Some(index) = value
                    .as_f64()
                    .filter(|index| *index >= 0.0)
                    .map(|index| index as usize)
                    && index < palette.entries.len()
                {
                    palette.select(index);
                    tools.clear_pick();
                    if tools.tool == Tool::Pick {
                        tools.select_mode(ToolMode::Place);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Writes the tools and palette to the toolbar's variables when they change.
pub(crate) fn show_tools(
    tools: Res<Tools>,
    palette: Res<Palette>,
    bookmarks: Res<Bookmarks>,
    blocks: Res<Assets<Block>>,
    mut toolbar: Single<&mut NekoUITree>,
) {
    if tools.is_changed() {
        tools.show(&mut toolbar);
    }
    if palette.is_changed() || tools.is_changed() || bookmarks.is_changed() {
        palette.show(&mut toolbar, &bookmarks);
        let current = tools.bookmark(&palette, &blocks);
        let selected = current
            .as_ref()
            .and_then(|current| bookmarks.position(current));
        toolbar.set_var("can-bookmark", current.is_some());
        toolbar.set_var("bookmarked", selected.is_some());
        toolbar.set_var(
            "bookmark-selected",
            selected.map_or(Value::Null, |index| {
                Value::from(Bookmarks::item_index(index) as f64)
            }),
        );
        if matches!(tools.picked, Some(Picked::Composite(_))) && !palette.is_swapped() {
            toolbar.set_var("palette-label", "Composite");
        }
    }
}

/// UI nodes, with their background and parent.
pub(crate) type UiNodes<'w, 's> =
    Query<'w, 's, (Option<&'static BackgroundColor>, Option<&'static ChildOf>), With<Node>>;

/// Whether the pointer is over a panel of the UI. The UI's root covers the
/// window without a background, so only nodes with one, and their contents,
/// count.
pub(crate) fn pointer_over_ui(hover_map: Option<&HoverMap>, nodes: &UiNodes) -> bool {
    let Some(hover_map) = hover_map else {
        return false;
    };
    hover_map
        .values()
        .flat_map(|hits| hits.keys())
        .any(|&entity| {
            let mut current = Some(entity);
            while let Some(entity) = current {
                let Ok((background, parent)) = nodes.get(entity) else {
                    return false;
                };
                if background.is_some_and(|color| !color.0.is_fully_transparent()) {
                    return true;
                }
                current = parent.map(ChildOf::parent);
            }
            false
        })
}

/// Reads the mouse and keyboard, and queues edits on the open world.
#[allow(clippy::too_many_arguments, reason = "Bevy system parameters")]
pub(crate) fn use_tools(
    mut state: Local<ToolState>,
    mut commands: Commands,
    mut editor: ResMut<Editor>,
    mut tools: ResMut<Tools>,
    mut palette: ResMut<Palette>,
    mut clipboard: ResMut<Clipboard>,
    (slice, gizmo): (Res<LayerSlice>, Res<TransformGizmo>),
    (mouse, keys, focus): (
        Res<ButtonInput<MouseButton>>,
        Res<ButtonInput<KeyCode>>,
        Res<NekoFocus>,
    ),
    (hover_map, nodes): (Option<Res<HoverMap>>, UiNodes),
    (mut wheel, mut cameras): (MessageReader<MouseWheel>, Query<&mut PanOrbitCamera>),
    mut buttons: MessageReader<NekoEvent>,
    mut worlds: Query<(&BWorld, &PickableWorld, &mut EditQueue)>,
    (chunks, fixed_actors): (Query<&BChunk>, Query<(&FixedActor, &ChildOf)>),
    (builtin, blocks, fixed_types, time): (
        Res<BuiltinContent>,
        Res<Assets<Block>>,
        Res<FixedActorTypes>,
        Res<Time>,
    ),
) {
    let root = editor.edit_world().filter(|_| !editor.is_busy());
    // In a schematic's markers layer, a hit on a block marks its own cell.
    let blocks_below = editor.idle_world().filter(|world| Some(*world) != root);
    let below = blocks_below
        .and_then(|world| worlds.get(world).ok())
        .and_then(|(_, picking, _)| picking.hovered);
    let Some((root, (world, picking, mut queue))) =
        root.and_then(|root| Some((root, worlds.get_mut(root).ok()?)))
    else {
        state.drag = None;
        state.last_line = None;
        wheel.clear();
        buttons.clear();
        if let Some(preview) = state.preview.take() {
            commands.entity(preview).despawn();
        }
        return;
    };

    // Only the open world's latest line can be continued.
    if state
        .last_line
        .as_ref()
        .is_some_and(|line| line.world != root)
    {
        state.last_line = None;
    }

    // Report what the edits did.
    while let Some(event) = queue.poll() {
        if let Some(line) = &mut state.last_line
            && !line.follow(&event)
        {
            state.last_line = None;
        }
        let message = match event {
            EditEvent::Applied(id, summary) if Some(id) == state.flood => {
                state.flood = None;
                format!("Filled {} blocks", summary.changed)
            }
            EditEvent::Applied(_, summary) if summary.clipped > 0 => format!(
                "Skipped {} blocks outside the world or in chunks that could not load",
                summary.clipped
            ),
            EditEvent::Applied(..) => continue,
            EditEvent::Failed(_, message) => {
                editor.warn(message, time.elapsed());
                continue;
            }
            EditEvent::Undone(_, summary) => format!("Undid {} changes", summary.changed),
            EditEvent::Redone(_, summary) => format!("Redid {} changes", summary.changed),
            EditEvent::NothingToUndo(_) => "Nothing to undo".into(),
            EditEvent::NothingToRedo(_) => "Nothing to redo".into(),
        };
        editor.status = message;
    }

    // The undo and redo buttons.
    for event in buttons.read() {
        match event.value.as_str() {
            Some("undo") if queue.undo_len() > 0 => {
                queue.undo();
            }
            Some("redo") if queue.redo_len() > 0 => {
                queue.redo();
            }
            _ => {}
        }
    }

    let ctrl = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    if focus.entity.is_none() {
        if !clipboard.is_pasting() && ctrl && keys.just_pressed(KeyCode::KeyZ) {
            if shift {
                queue.redo();
            } else {
                queue.undo();
            }
        } else if !clipboard.is_pasting() && ctrl && keys.just_pressed(KeyCode::KeyY) {
            queue.redo();
        }
        if keys.just_pressed(KeyCode::Escape) {
            state.drag = None;
            state.last_line = None;
        }
        if !clipboard.is_pasting()
            && !ctrl
            && !keys.any_pressed([
                KeyCode::AltLeft,
                KeyCode::AltRight,
                KeyCode::SuperLeft,
                KeyCode::SuperRight,
            ])
            && let Some((mode, ..)) = ToolMode::OPTIONS
                .into_iter()
                .find(|(_, _, key)| keys.just_pressed(*key))
        {
            tools.select_mode(mode);
        }
    }

    if tools.tool == Tool::Chunk && editor.schematic.is_some() {
        tools.select_mode(ToolMode::Place);
    }
    let brush = tools.active_brush();
    let active = (tools.tool, tools.mode, brush, tools.shape_mode);
    if state.active != active {
        state.active = active;
        state.last_line = None;
        state.drag = None;
    }
    if clipboard.is_pasting() {
        state.drag = None;
    }

    let line_tool = tools.tool == Tool::Brush && brush == Brush::Line;
    let placing_actor = tools.is_placing() && palette.selected().is_some_and(|entry| entry.fixed);
    if focus.entity.is_none() && !clipboard.is_pasting() {
        let steps = i32::from(keys.just_pressed(KeyCode::BracketRight))
            - i32::from(keys.just_pressed(KeyCode::BracketLeft));
        if steps != 0 {
            if placing_actor {
                tools.actor_rotation = tools.actor_rotation.then(FixedActorRotation::new(-steps));
            } else if line_tool && tools.thicken(steps) && state.drag.is_none() {
                editor.status = format!("Lines are {} blocks thick", tools.thickness);
            }
        }
    }

    if tools.tool == Tool::Chunk {
        wheel.clear();
        if let Some(preview) = state.preview.take() {
            commands.entity(preview).despawn();
        }
        if let Ok(mut camera) = cameras.get_mut(editor.camera()) {
            camera.enabled = true;
        }
        return;
    }

    // The pointer on a transform handle is not on the world.
    let over_ui = pointer_over_ui(hover_map.as_deref(), &nodes) || gizmo.captures_pointer();
    // While a paste is lined up, clicks move it instead.
    let hovered = picking
        .hovered
        .map(|hit| Hover { hit, inside: false })
        .or(below.map(|hit| Hover { hit, inside: true }))
        .filter(|_| !over_ui && !clipboard.is_pasting());
    let air = builtin.air();
    let slice_y = slice.max_y();
    let outside_slice = |top| slice_y.is_some_and(|height| top > height);
    let selecting = tools.tool == Tool::Brush && tools.mode == ToolMode::Select;
    let editing = tools.tool != Tool::Pick && !selecting;
    let mode = if shift && !selecting {
        ToolMode::Erase
    } else {
        tools.mode
    };
    let erase = if matches!(tools.tool, Tool::Rotate | Tool::EditBlock) {
        false
    } else if tools.tool == Tool::Brush {
        mode == ToolMode::Erase
    } else {
        shift
    };
    let inside = if tools.tool == Tool::Brush {
        mode != ToolMode::Place
    } else {
        shift
            || matches!(
                tools.tool,
                Tool::Pick | Tool::Flood | Tool::Composite | Tool::Rotate | Tool::EditBlock
            )
    };
    let hover_target = hovered.map(|hovered| target(hovered, inside));

    // R turns the hovered block around Y, Shift+R around X and Ctrl+R
    // around Z. A composite block turns all its parts.
    if focus.entity.is_none()
        && editing
        && !matches!(tools.tool, Tool::Rotate | Tool::EditBlock)
        && keys.just_pressed(KeyCode::KeyR)
        && let Some(hovered) = hovered
        && !outside_slice(hovered.hit.pos.y)
        && state.drag.is_none()
    {
        let axis = if shift {
            RotationAxis::X
        } else if ctrl {
            RotationAxis::Z
        } else {
            RotationAxis::Y
        };
        queue.push(RotateBlock {
            pos: hovered.hit.pos,
            axis,
        });
    }
    let placement_size = palette
        .selected()
        .filter(|_| placing_actor && !line_tool)
        .and_then(|entry| fixed_types.size(&entry.block))
        .map_or(UVec3::ONE, |size| tools.actor_rotation.size(size));
    let placement_bounds = |pos: BlockPos| {
        BlockBox::from_corners(pos, BlockPos(*pos + placement_size.as_ivec3() - IVec3::ONE))
    };
    let hover_bounds = |pos| {
        if inside {
            BlockBox::single(pos)
        } else {
            placement_bounds(pos)
        }
    };
    let hover_invalid =
        editing && hover_target.is_some_and(|pos| outside_slice(hover_bounds(pos).max().y));
    let mut rejected_drag = None;

    // The wheel raises and lowers a dragged shape.
    let lines: f32 = wheel
        .read()
        .map(|event| match event.unit {
            MouseScrollUnit::Line => event.y,
            MouseScrollUnit::Pixel => event.y / PIXELS_PER_STEP,
        })
        .sum();

    // Brushes share drag geometry and commit one edit on release.
    if let Some(drag) = &mut state.drag {
        let moved = hovered
            .is_some_and(|hovered| drag.set_end(target(hovered, drag.mode != ToolMode::Place)));
        let wheel = if line_tool && ctrl {
            Wheel::BothEnds
        } else {
            Wheel::Height
        };
        let thicker = line_tool && tools.thickness != drag.thickness;
        drag.set_thickness(tools.thickness);
        if drag.scroll(lines, wheel) || thicker || (moved && line_tool) {
            editor.status = drag.describe(brush);
        }
        if !mouse.pressed(MouseButton::Left) {
            let mut drag = state.drag.take().unwrap();
            if selecting {
                let bounds = drag.bounds();
                clipboard.selection = Some(bounds);
                let size = bounds.size();
                editor.status = format!("Selected {} x {} x {} blocks", size.x, size.y, size.z);
            } else {
                let continuing = line_tool && drag.is_click();
                let shape: Option<Box<dyn Shape>> = if continuing {
                    match &mut state.last_line {
                        Some(line) => Some(Box::new(line.segment(drag.anchor, tools.thickness))),
                        None => {
                            editor.status =
                                "Drag to draw a line. A click continues the latest line.".into();
                            None
                        }
                    }
                } else if brush == Brush::Cuboid && drag.is_click() {
                    // Every Cuboid click covers one cell, even with Walls
                    // enabled.
                    Some(Box::new(Cuboid(drag.bounds())))
                } else {
                    Some(drag.shape(brush, tools.shape_mode))
                };
                if let Some(shape) = shape {
                    let single = !line_tool && drag.is_click();
                    let top = if single && drag.mode == ToolMode::Place {
                        placement_bounds(drag.anchor).max().y
                    } else {
                        shape.bounds().max().y
                    };
                    if outside_slice(top) {
                        rejected_drag = Some(drag);
                    } else {
                        let fixed = single
                            && block_at(world, &chunks, &fixed_actors, drag.anchor)
                                .is_some_and(|(_, _, rotation)| rotation.is_some());
                        match brush_edit(shape, &drag, single, fixed, &palette, &tools, air) {
                            Ok(edit) => {
                                let id = queue.push_boxed(edit);
                                match &mut state.last_line {
                                    Some(line) if continuing => {
                                        line.end = drag.anchor;
                                        line.next = None;
                                        line.pending.push(id);
                                    }
                                    _ if line_tool => {
                                        state.last_line =
                                            Some(LastLine::new(root, drag.line_end(), id))
                                    }
                                    _ => state.last_line = None,
                                }
                            }
                            Err(message) => editor.status = message.into(),
                        }
                    }
                }
            }
        }
    } else if let Some(hovered) = hovered
        && mouse.just_pressed(MouseButton::Left)
        && !hover_invalid
    {
        match tools.tool {
            Tool::Brush => state.drag = Some(Drag::new(target(hovered, inside), mode)),
            // Fills the clicked block and the ones like it around it.
            Tool::Flood => {
                let block = match palette.selected() {
                    _ if erase => Some(air.clone()),
                    Some(entry) if entry.fixed => {
                        editor.status = "Flood fill cannot place fixed actors".into();
                        None
                    }
                    Some(entry) => Some(entry.block.clone()),
                    None => {
                        editor.status = "Select a block in the palette first".into();
                        None
                    }
                };
                if let Some(block) = block {
                    let start = hovered.hit.pos;
                    let bounds = flood_bounds(start, clipboard.selection, FLOOD_RADIUS);
                    let mut max = bounds.max();
                    if let Some(height) = slice_y {
                        max.y = max.y.min(height);
                    }
                    let bounds = BlockBox::from_corners(bounds.min(), max);
                    let chunks = bounds
                        .chunks()
                        .filter(|chunk| world.get_chunk(*chunk).is_some())
                        .collect();
                    state.flood = Some(queue.push(FloodFill {
                        start,
                        block,
                        bounds,
                        chunks,
                    }));
                }
            }
            Tool::Pick => {
                let picked = block_at(world, &chunks, &fixed_actors, hovered.hit.pos);
                if let Some((block, state, rotation)) = picked {
                    let asset = blocks.get(&block);
                    let name = asset.map_or("This block", |block| block.name());
                    if block == *builtin.composite()
                        && !palette.is_swapped()
                        && let Some(chunk) = world
                            .get_chunk(hovered.hit.pos.chunk_pos())
                            .and_then(|entity| chunks.get(entity).ok())
                        && let Some(parts) = chunk.composition(state)
                    {
                        tools.clear_pick();
                        tools.picked = Some(Picked::Composite(parts.to_vec()));
                        tools.select_mode(ToolMode::Place);
                        palette.selected = None;
                        editor.status = format!("Picked {name}");
                    } else if palette.select_block(&block).is_some() {
                        tools.clear_pick();
                        if let Some(rotation) = rotation {
                            tools.actor_rotation = rotation;
                            tools.picked = Some(Picked::Actor);
                            tools.select_mode(ToolMode::Place);
                        } else {
                            tools.pick_state(block.id(), state, asset);
                        }
                        editor.status = format!("Picked {name}");
                    } else {
                        editor.status = format!("{name} is not in the palette");
                    }
                }
            }
            Tool::Rotate | Tool::EditBlock => {}
            _ if erase => {
                let pos = hovered.hit.pos;
                let fixed = world
                    .get_chunk(pos.chunk_pos())
                    .and_then(|chunk| chunks.get(chunk).ok())
                    .and_then(|chunk| chunk.get_fixed_actor(pos.local_pos()));
                if fixed.is_some() {
                    queue.push(RemoveFixedActor(pos));
                } else {
                    queue.push(RegionModify::single(pos, air.clone()));
                }
            }
            tool @ (Tool::Slab
            | Tool::Ramp
            | Tool::Edge
            | Tool::Corner
            | Tool::Stairs
            | Tool::Composite) => {
                let current = block_at(world, &chunks, &fixed_actors, hovered.hit.pos);
                match shaped_edit(
                    tool,
                    &tools,
                    palette.selected(),
                    &blocks,
                    hovered,
                    current,
                    ctrl,
                ) {
                    Ok(edit) => {
                        queue.push_boxed(edit);
                    }
                    Err(message) => editor.status = message,
                }
            }
            Tool::Chunk => unreachable!("chunk tools are handled separately"),
        }
    }

    // The wheel resizes the shape instead of zooming while dragging.
    let dragging = state.drag.is_some();
    if let Ok(mut camera) = cameras.get_mut(editor.camera())
        && camera.enabled == dragging
    {
        camera.enabled = !dragging;
    }

    // The outline of what a click or drag would change.
    let state = &mut *state;
    let continuation = state.last_line.as_mut().filter(|_| line_tool);
    let preview = match state.drag.as_mut().or(rejected_drag.as_mut()) {
        Some(drag) if drag.is_click() && continuation.is_some() => {
            let line = continuation.unwrap().segment(drag.anchor, tools.thickness);
            let shape: Arc<dyn Shape> = Arc::new(line);
            Some((shape, drag.mode == ToolMode::Erase))
        }
        Some(drag) if drag.is_click() && !line_tool => {
            let bounds = if drag.mode == ToolMode::Place {
                placement_bounds(drag.anchor)
            } else {
                drag.bounds()
            };
            let shape: Arc<dyn Shape> = Arc::new(Cuboid(bounds));
            Some((shape, drag.mode == ToolMode::Erase))
        }
        Some(drag) => Some((
            Arc::from(drag.shape(
                brush,
                if selecting {
                    ShapeMode::Fill
                } else {
                    tools.shape_mode
                },
            )),
            drag.mode == ToolMode::Erase,
        )),
        None => hover_target.map(|pos| {
            let shape: Arc<dyn Shape> = if let Some(line) = continuation {
                Arc::new(line.segment(pos, tools.thickness))
            } else if line_tool {
                Arc::new(Line::new(pos, pos, tools.thickness))
            } else {
                Arc::new(Cuboid(hover_bounds(pos)))
            };
            (shape, erase)
        }),
    };
    match preview {
        Some((shape, erase)) => {
            let invalid = editing && outside_slice(shape.bounds().max().y);
            if invalid && editor.status != SLICE_EDIT_ERROR {
                editor.status = SLICE_EDIT_ERROR.into();
            } else if !invalid && editor.status == SLICE_EDIT_ERROR {
                editor.status.clear();
            }
            let color = match tools.tool {
                _ if invalid => INVALID_COLOR,
                Tool::Pick => PICK_COLOR,
                _ if selecting => SELECT_COLOR,
                _ if erase => ERASE_COLOR,
                _ => PLACE_COLOR,
            };
            let preview = ShapePreview {
                world: root,
                shape,
                color,
            };
            let mut entity = match state.preview {
                Some(entity) => {
                    let mut entity = commands.entity(entity);
                    entity.insert(preview);
                    entity
                }
                None => {
                    let entity = commands.spawn(preview);
                    state.preview = Some(entity.id());
                    entity
                }
            };
            let volume = if selecting {
                Some(PreviewVolume::Select)
            } else if erase && !invalid {
                Some(PreviewVolume::Erase)
            } else {
                None
            };
            if let Some(volume) = volume {
                entity.insert((ThickOutline, volume));
            } else {
                entity.remove::<(ThickOutline, PreviewVolume)>();
            }
            let ghost = hovered
                .filter(|_| !invalid && !hover_invalid)
                .and_then(|hovered| {
                    placement_ghost(
                        &tools,
                        &palette,
                        &blocks,
                        hovered,
                        state.drag.as_ref(),
                        mode,
                        shift,
                        ctrl,
                    )
                })
                .map(|(pos, model)| GhostTarget {
                    world: root,
                    pos,
                    model,
                });
            if let Some(ghost) = ghost {
                entity.insert(ghost);
            } else {
                entity.remove::<GhostTarget>();
            }
        }
        None => {
            if editor.status == SLICE_EDIT_ERROR {
                editor.status.clear();
            }
            if let Some(entity) = state.preview.take() {
                commands.entity(entity).despawn();
            }
        }
    }
}

/// Build the edit for a completed editing brush, with actor operations reserved
/// for single clicks. Selection uses the bounds directly and never queues an
/// edit.
fn brush_edit(
    shape: Box<dyn Shape>,
    drag: &Drag,
    single: bool,
    fixed: bool,
    palette: &Palette,
    tools: &Tools,
    air: &Handle<Block>,
) -> Result<Box<dyn Edit>, &'static str> {
    let mode = drag.mode;
    let anchor = drag.anchor;
    if mode == ToolMode::Erase {
        return Ok(if fixed {
            Box::new(RemoveFixedActor(anchor))
        } else {
            Box::new(RegionModify::new(shape, SingleBlock(air.clone())))
        });
    }
    if mode == ToolMode::Place
        && !palette.is_swapped()
        && let Some(Picked::Composite(parts)) = &tools.picked
    {
        return Ok(Box::new(BrushEdit {
            shape,
            fill: BrushFill::Composite(parts.clone()),
        }));
    }
    let entry = palette
        .selected()
        .ok_or("Select a block in the palette first")?;
    if entry.fixed {
        if mode != ToolMode::Place || !single {
            return Err("Fixed actors can only be placed with a single click");
        }
        return Ok(Box::new(
            PlaceFixedActor {
                anchor,
                block: entry.block.clone(),
            }
            .with_rotation(tools.actor_rotation),
        ));
    }
    let block = entry.block.clone();
    let fill = match mode {
        ToolMode::Paint => BrushFill::Paint {
            block,
            air: air.clone(),
        },
        ToolMode::Place => match tools.picked_state(entry) {
            Some(state) => BrushFill::State(block, state),
            None => return Ok(Box::new(RegionModify::new(shape, SingleBlock(block)))),
        },
        ToolMode::Select | ToolMode::Erase => {
            unreachable!("selection and erase handled separately")
        }
    };
    Ok(Box::new(BrushEdit { shape, fill }))
}

/// The edit a shape tool or the composite tool makes for a click.
///
/// A shape tool places the selected block, which must have the tool's
/// shape, in front of the hovered block. With Ctrl, it gives the hovered
/// block of that shape the tool's settings instead. The composite tool adds
/// the selected block to the hovered cell. Placed blocks stand on the
/// clicked face, and shapes get their tool's settings.
fn shaped_edit(
    tool: Tool,
    tools: &Tools,
    selected: Option<&PaletteEntry>,
    blocks: &Assets<Block>,
    hovered: Hover,
    current: Option<(Handle<Block>, u16, Option<FixedActorRotation>)>,
    reshape: bool,
) -> Result<Box<dyn Edit>, String> {
    let kind = tool.shape_kind();
    if let (Some(kind), true) = (kind, reshape) {
        let (block, state, _) = current
            .filter(|(block, _, _)| {
                blocks
                    .get(block)
                    .is_some_and(|asset| asset.shape_kind() == Some(kind))
            })
            .ok_or_else(|| format!("Ctrl+click a {} block to resize it", kind.name()))?;
        return Ok(Box::new(SetBlock {
            pos: hovered.hit.pos,
            block,
            state: tools.shapes.properties(kind).apply(state),
        }));
    }
    let (entry, state) = shaped_placement(tool, tools, selected, blocks, hovered)?;
    let block = entry.block.clone();
    Ok(match tool {
        Tool::Composite => Box::new(AddToComposite {
            pos: target(hovered, true),
            block,
            state,
        }),
        _ => Box::new(SetBlock {
            pos: target(hovered, false),
            block,
            state,
        }),
    })
}

fn shaped_placement<'a>(
    tool: Tool,
    tools: &Tools,
    selected: Option<&'a PaletteEntry>,
    blocks: &Assets<Block>,
    hovered: Hover,
) -> Result<(&'a PaletteEntry, u16), String> {
    let kind = tool.shape_kind();
    let entry = selected.ok_or("Select a block in the palette first")?;
    if entry.fixed {
        return Err("Fixed actors cannot be shaped or combined".into());
    }
    let asset = blocks
        .get(&entry.block)
        .ok_or("The block is still loading")?;
    if let Some(kind) = kind
        && asset.shape_kind() != Some(kind)
    {
        return Err(format!(
            "{} is not a {} block. Select one in the palette.",
            asset.name(),
            kind.name()
        ));
    }
    let normal = hovered.hit.face.direction_vector();
    let state = match (tools.picked_state(entry), asset.shape_kind()) {
        (Some(state), Some(kind)) => {
            let properties = tools.shapes.properties(kind);
            if asset.shape(state) == Some(properties) {
                state
            } else {
                properties.apply(state)
            }
        }
        (Some(state), None) => state,
        (None, _) => tools.shapes.placement_state(asset, normal),
    };
    Ok((entry, state))
}

fn placement_ghost(
    tools: &Tools,
    palette: &Palette,
    blocks: &Assets<Block>,
    hovered: Hover,
    drag: Option<&Drag>,
    mode: ToolMode,
    shift: bool,
    ctrl: bool,
) -> Option<(BlockPos, GhostModel)> {
    let pos = target(hovered, false);
    if tools.tool.shape_kind().is_some() && !shift && !ctrl {
        let (entry, state) =
            shaped_placement(tools.tool, tools, palette.selected(), blocks, hovered).ok()?;
        return Some((pos, GhostModel::Block(entry.block.clone(), state)));
    }
    if tools.tool != Tool::Brush || drag.map_or(mode, |drag| drag.mode) != ToolMode::Place {
        return None;
    }
    if !palette.is_swapped()
        && let Some(Picked::Composite(parts)) = &tools.picked
    {
        return Some((pos, GhostModel::Composite(parts.clone())));
    }
    let entry = palette.selected()?;
    if entry.fixed {
        if tools.active_brush() == Brush::Line || drag.is_some_and(|drag| !drag.is_click()) {
            return None;
        }
        Some((
            pos,
            GhostModel::Actor(entry.block.clone(), tools.actor_rotation),
        ))
    } else {
        Some((
            pos,
            GhostModel::Block(entry.block.clone(), tools.picked_state(entry).unwrap_or(0)),
        ))
    }
}

/// The block and state at a cell. For a fixed actor, its marker and rotation.
fn block_at(
    world: &BWorld,
    chunks: &Query<&BChunk>,
    fixed_actors: &Query<(&FixedActor, &ChildOf)>,
    pos: BlockPos,
) -> Option<(Handle<Block>, u16, Option<FixedActorRotation>)> {
    let chunk = chunks.get(world.get_chunk(pos.chunk_pos())?).ok()?;
    let Some(actor) = chunk.get_fixed_actor(pos.local_pos()) else {
        let (block, state) = chunk.get_block_with_state(pos.local_pos());
        return Some((block.clone(), state, None));
    };
    // The anchor cell holds the marker block.
    let (actor, parent) = fixed_actors.get(actor).ok()?;
    let anchor_chunk = chunks.get(parent.parent()).ok()?;
    Some((
        anchor_chunk.get_block(actor.pos()).clone(),
        0,
        Some(actor.rotation()),
    ))
}

/// Makes every chunk pickable, so the tools can target its blocks.
pub(crate) fn make_chunks_pickable(add: On<Add<BChunk>>, mut commands: Commands) {
    commands.entity(add.entity).insert(PickableChunk);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wheel_raises_the_top_then_lowers_the_bottom() {
        let mut drag = Drag::new(BlockPos::new(1, 2, 3), ToolMode::Place);
        drag.end = BlockPos::new(10, 3, 10);
        let corners = |drag: &Drag| {
            let bounds = drag.bounds();
            (*bounds.min(), *bounds.max())
        };
        assert_eq!(corners(&drag), (IVec3::new(1, 2, 3), IVec3::new(10, 3, 10)));
        let steps = [
            (3.0, IVec3::new(1, 2, 3), IVec3::new(10, 6, 10)),
            (-2.0, IVec3::new(1, 2, 3), IVec3::new(10, 4, 10)),
            // The top reaches the dragged area, then the bottom drops.
            (-2.0, IVec3::new(1, 1, 3), IVec3::new(10, 3, 10)),
            (-2.0, IVec3::new(1, -1, 3), IVec3::new(10, 3, 10)),
            // Back up: the bottom rises first.
            (4.0, IVec3::new(1, 2, 3), IVec3::new(10, 4, 10)),
        ];
        for (lines, min, max) in steps {
            assert!(drag.scroll(lines, Wheel::Height));
            assert_eq!(corners(&drag), (min, max), "after {lines}");
        }
    }

    #[test]
    fn lines_thicken_and_the_wheel_lifts_both_ends() {
        let mut drag = Drag::new(BlockPos::new(0, 0, 0), ToolMode::Place);
        drag.set_end(BlockPos::new(8, 0, 0));
        assert_eq!(drag.line().len(), 9);
        drag.set_thickness(3);
        assert!(drag.line().contains(BlockPos::new(4, 1, 1)));
        drag.set_thickness(1);
        assert!(!drag.line().contains(BlockPos::new(4, 1, 1)));

        // Both ends rise together; the far end rises on its own.
        assert!(drag.scroll(3.0, Wheel::BothEnds));
        assert!(drag.scroll(2.0, Wheel::Height));
        let line = drag.line();
        assert!(line.contains(BlockPos::new(0, 3, 0)));
        assert!(line.contains(BlockPos::new(8, 5, 0)));
        assert!(!line.contains(BlockPos::new(0, 0, 0)));
    }

    #[test]
    fn only_the_latest_edit_can_be_continued_as_a_line() {
        use bones_cubed::edit::queue::EditSummary;

        let mut queue = EditQueue::default();
        let mut edit = || queue.push(RegionModify::single(BlockPos::default(), default()));
        let (first, second, other) = (edit(), edit(), edit());
        let applied = |id| EditEvent::Applied(id, EditSummary::default());

        let mut line = LastLine::new(Entity::PLACEHOLDER, BlockPos::new(4, 0, 0), first);
        let segment = line.segment(BlockPos::new(4, 0, 6), 1);
        assert!(segment.contains(BlockPos::new(4, 0, 0)));
        assert!(segment.contains(BlockPos::new(4, 0, 6)));
        assert_eq!(segment.len(), 7);
        assert!(line.segment(BlockPos::new(4, 0, 6), 3).len() > 7);

        // A second segment may be queued before the first one applies.
        line.pending.push(second);
        assert!(line.follow(&applied(first)));
        assert!(line.follow(&applied(second)));
        // Any other edit, or an undo, ends the line.
        assert!(!line.follow(&applied(other)));
        assert!(!line.follow(&EditEvent::Undone(other, EditSummary::default())));
    }

    #[test]
    fn clicks_are_drags_that_go_nowhere() {
        let mut drag = Drag::new(BlockPos::new(1, 1, 1), ToolMode::Place);
        assert!(drag.is_click());
        drag.scroll(1.0, Wheel::BothEnds);
        assert!(!drag.is_click());
        let mut drag = Drag::new(BlockPos::new(1, 1, 1), ToolMode::Place);
        drag.set_end(BlockPos::new(2, 1, 1));
        assert!(!drag.is_click());
        assert_eq!(drag.line_end(), BlockPos::new(2, 1, 1));
    }

    #[test]
    fn partial_scrolls_add_up_to_steps() {
        let mut drag = Drag::new(BlockPos::new(0, 0, 0), ToolMode::Place);
        assert!(!drag.scroll(0.4, Wheel::Height));
        assert!(!drag.scroll(0.4, Wheel::Height));
        assert!(drag.scroll(0.4, Wheel::Height));
        assert_eq!(drag.bounds().size(), UVec3::new(1, 2, 1));
        // 0.2 left over, minus 1.5: one step down, -0.3 left over.
        assert!(drag.scroll(-1.5, Wheel::Height));
        assert_eq!(drag.bounds().size(), UVec3::ONE);
        assert!(drag.scroll(-0.8, Wheel::Height));
        assert_eq!(drag.bounds().size(), UVec3::new(1, 2, 1));
        assert_eq!(drag.bounds().min(), BlockPos::new(0, -1, 0));
    }

    #[test]
    fn shape_tools_build_their_shapes() {
        let bounds = BlockBox::from_corners(BlockPos::new(0, 0, 0), BlockPos::new(4, 4, 4));
        let count = |brush, mode| {
            let shape = brush_shape(brush, mode, bounds);
            assert_eq!(shape.bounds(), bounds);
            bounds.blocks().filter(|pos| shape.contains(*pos)).count()
        };
        assert_eq!(count(Brush::Cuboid, ShapeMode::Fill), 125);
        // A 5³ box without its 3³ inside.
        assert_eq!(count(Brush::Cuboid, ShapeMode::Hollow), 98);
        // Without the 3×5×3 column inside.
        assert_eq!(count(Brush::Cuboid, ShapeMode::Walls), 80);
        assert!(count(Brush::Sphere, ShapeMode::Fill) < 125);
        assert!(count(Brush::Cone, ShapeMode::Fill) < count(Brush::Cylinder, ShapeMode::Fill));
    }

    #[test]
    fn toolbar_events_change_the_tools() {
        let mut tools = Tools::default();
        assert!(tools.apply("brush", &Value::from("sphere")));
        assert!(tools.apply("shape-mode", &Value::from("walls")));
        assert!(!tools.apply("search", &Value::from("grass")));
        assert_eq!(
            tools,
            Tools {
                brush: Brush::Sphere,
                shape_mode: ShapeMode::Walls,
                ..Tools::default()
            }
        );
        assert!(tools.apply("actor-rotation", &Value::from("right")));
        assert_eq!(tools.actor_rotation, FixedActorRotation::Right);
        assert!(tools.apply("actor-rotation", &Value::from("left")));
        assert_eq!(tools.actor_rotation, FixedActorRotation::None);

        // Lines are 1 to 16 blocks thick.
        assert!(tools.thicken(2));
        assert_eq!(tools.thickness, 3);
        assert!(tools.thicken(-5));
        assert!(!tools.thicken(-1));
        assert_eq!(tools.thickness, 1);
        tools.thicken(100);
        assert_eq!(tools.thickness, MAX_LINE_THICKNESS);
        // Shape tool settings are tool settings too.
        assert!(tools.apply("slab-height", &Value::from(8.0)));
        assert_eq!(tools.shapes.slab.height, 7);
        assert!(tools.apply("tool", &Value::from("composite")));
        assert_eq!(tools.tool, Tool::Composite);
        assert_eq!(Tool::parse("stairs"), Some(Tool::Stairs));
        assert_eq!(Tool::Stairs.shape_kind(), Some(ShapeKind::Stairs));
        // Unknown names are ignored and preserve the existing tool.
        tools.apply("tool", &Value::from("hammer"));
        assert_eq!(tools.tool, Tool::Composite);

        tools.apply("tool-mode", &Value::from("paint"));
        assert_eq!(
            (tools.tool, tools.mode, tools.active_brush()),
            (Tool::Brush, ToolMode::Paint, Brush::Sphere)
        );
        tools.apply("brush", &Value::from("cone"));
        assert_eq!(
            (tools.mode, tools.active_brush()),
            (ToolMode::Paint, Brush::Cone)
        );
        tools.apply("tool-mode", &Value::from("select"));
        tools.apply("brush", &Value::from("line"));
        assert_eq!(
            (tools.mode, tools.active_brush()),
            (ToolMode::Select, Brush::Cuboid)
        );
        tools.apply("tool-mode", &Value::from("erase"));
        assert_eq!(
            (tools.mode, tools.active_brush()),
            (ToolMode::Erase, Brush::Cone)
        );
    }
}
