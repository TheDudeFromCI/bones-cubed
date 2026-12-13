//! Selections and the floating schematic shared by copying, pasting and moving.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use bevy::ecs::system::SystemParam;
use bevy::picking::hover::HoverMap;
use bevy::prelude::*;
use bevy::tasks::futures::check_ready;
use bevy::tasks::{IoTaskPool, Task};
use bones_cubed::block::asset::Block;
use bones_cubed::edit::edit::{Edit, EditContext};
use bones_cubed::edit::gizmos::{ShapePreview, ThickOutline};
use bones_cubed::edit::queue::{EditQueue, HistoryState};
use bones_cubed::edit::shape::{Axis, BlockBox, Cuboid};
use bones_cubed::edit::writer::EditWriter;
use bones_cubed::schematic::capture::SchematicCapture;
use bones_cubed::schematic::format::{EXTENSION, SchematicFile};
use bones_cubed::schematic::paste::{CellState, PasteSchematic};
use bones_cubed::schematic::schematic::Schematic;
use bones_cubed::world::builtin::BuiltinContent;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::pack::ContentRegistry;
use bones_cubed::world::picking::PickableWorld;
use bones_cubed::world::pos::{BlockPos, ChunkPos};
use bones_cubed::world::remesh::RenderedChunk;
use bones_cubed::world::world::BWorld;
use neko_maid::NekoFocus;
use neko_maid::prelude::*;
use rfd::AsyncFileDialog;

use crate::document::Editor;
use crate::ghost::GhostWorld;
use crate::preview_volume::{PreviewVolume, SELECT_COLOR};
use crate::toast::Toast;
use crate::tools::{Tool, ToolMode, Tools, UiNodes, pointer_over_ui};
use crate::transform_gizmo::{GizmoAction, GizmoKind, GizmoTarget, TransformGizmo};

const PASTE_COLOR: Color = Color::srgb(0.45, 1.0, 0.55);
const SOURCE_COLOR: Color = Color::srgb(1.0, 0.66, 0.28);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Following,
    Paste,
    Move {
        source: BlockBox,
        history: HistoryState,
    },
}

/// A schematic being lined up before it is pasted.
pub(crate) struct Paste {
    /// The schematic as it will be pasted, turned and mirrored.
    schematic: Arc<Schematic>,
    /// Where its minimum corner goes.
    origin: BlockPos,
    phase: Phase,
    marked: bool,
    /// The temporary world that shows it.
    preview: Option<Entity>,
    /// The outline of its box.
    outline: Option<Entity>,
    /// The preview's blocks must be rebuilt.
    rebuild: bool,
    /// Where the preview's marked cells were last worked out for.
    resolved: Option<BlockPos>,
    /// A move the selection's handles started. It is confirmed as soon as no
    /// arrow is being dragged.
    immediate: bool,
    /// Whether it was turned or mirrored.
    transformed: bool,
}

impl Paste {
    fn new(schematic: Arc<Schematic>, origin: BlockPos, phase: Phase) -> Self {
        let marked = schematic.cells().any(|(_, _, marker)| marker.is_some());
        Self {
            marked,
            schematic,
            origin,
            phase,
            preview: None,
            outline: None,
            rebuild: true,
            resolved: None,
            immediate: false,
            transformed: false,
        }
    }

    /// The world box the paste covers.
    fn bounds(&self) -> BlockBox {
        let max = *self.origin + self.schematic.size().as_ivec3() - IVec3::ONE;
        BlockBox::from_corners(self.origin, BlockPos(max))
    }

    /// Replaces the schematic with a turned or mirrored one, keeping the
    /// center of its box in place.
    fn transform(&mut self, change: impl FnOnce(&Schematic) -> Schematic) {
        let old = self.schematic.size().as_ivec3();
        let schematic = change(&self.schematic);
        let new = schematic.size().as_ivec3();
        self.origin = BlockPos(*self.origin + (old - new).div_euclid(IVec3::splat(2)));
        self.schematic = Arc::new(schematic);
        self.rebuild = true;
        self.resolved = None;
        self.transformed = true;
    }

    /// Like [`Self::transform`] for a change that may not be possible.
    /// Returns whether it was.
    fn try_transform(&mut self, change: impl FnOnce(&Schematic) -> Option<Schematic>) -> bool {
        let Some(schematic) = change(&self.schematic) else {
            return false;
        };
        self.transform(|_| schematic);
        true
    }

    /// Whether a move would leave the blocks where they are.
    fn unmoved(&self) -> bool {
        match self.phase {
            Phase::Move { source, .. } => !self.transformed && self.origin == source.min(),
            _ => false,
        }
    }

    /// Applies a button of the paste panel. Returns `false` for an unknown
    /// one.
    fn apply(&mut self, action: &str, blocks: &Assets<Block>) -> bool {
        let step = match action {
            "x-" => -IVec3::X,
            "x+" => IVec3::X,
            "y-" => -IVec3::Y,
            "y+" => IVec3::Y,
            "z-" => -IVec3::Z,
            "z+" => IVec3::Z,
            "rotate-left" => {
                self.transform(|schematic| schematic.rotated(1, blocks));
                return true;
            }
            "rotate-right" => {
                self.transform(|schematic| schematic.rotated(-1, blocks));
                return true;
            }
            "mirror-x" => {
                self.transform(|schematic| schematic.mirrored(Axis::X, blocks));
                return true;
            }
            "mirror-y" => {
                self.transform(|schematic| schematic.mirrored(Axis::Y, blocks));
                return true;
            }
            "mirror-z" => {
                self.transform(|schematic| schematic.mirrored(Axis::Z, blocks));
                return true;
            }
            _ => return false,
        };
        self.origin = BlockPos(*self.origin + step);
        true
    }

    fn info(&self) -> String {
        let (pos, size) = (self.origin, self.schematic.size());
        format!(
            "At {}, {}, {}  |  {} x {} x {} blocks",
            pos.x, pos.y, pos.z, size.x, size.y, size.z
        )
    }
}

/// The selection, the copied schematic and the paste being lined up.
#[derive(Resource, Default)]
pub(crate) struct Clipboard {
    /// The world they belong to. Switching worlds clears them, except the
    /// copied schematic.
    world: Option<Entity>,
    pub(crate) selection: Option<BlockBox>,
    selection_outline: Option<Entity>,
    /// The copied schematic and where it was copied from.
    copied: Option<(Arc<Schematic>, BlockPos)>,
    paste: Option<Paste>,
    pending_move: Option<PendingMove>,
    /// A save dialog, with the file's bytes.
    export: Option<(Task<Option<PathBuf>>, Vec<u8>)>,
    /// An open dialog.
    import: Option<Task<Option<PathBuf>>>,
}

impl Clipboard {
    /// Whether clipboard placement owns scene input.
    pub(crate) fn is_pasting(&self) -> bool {
        self.paste.is_some() || self.pending_move.is_some()
    }

    pub(crate) fn has_dialog(&self) -> bool {
        self.export.is_some() || self.import.is_some()
    }

    /// Starts lining up a paste at `origin`.
    fn start_paste(
        &mut self,
        schematic: Arc<Schematic>,
        origin: BlockPos,
        phase: Phase,
        commands: &mut Commands,
    ) {
        self.cancel_paste(commands);
        self.paste = Some(Paste::new(schematic, origin, phase));
    }

    /// Starts lining up a paste without a copied schematic.
    #[cfg(test)]
    pub(crate) fn paste_for_test(&mut self, schematic: Arc<Schematic>, origin: BlockPos) {
        self.paste = Some(Paste::new(schematic, origin, Phase::Paste));
    }

    /// The preview world of the paste, once it is spawned.
    #[cfg(test)]
    pub(crate) fn preview(&self) -> Option<Entity> {
        self.paste.as_ref()?.preview
    }

    fn cancel_paste(&mut self, commands: &mut Commands) {
        if let Some(paste) = self.paste.take() {
            for entity in [paste.preview, paste.outline].into_iter().flatten() {
                commands.entity(entity).despawn();
            }
        }
    }

    fn show(&self, tree: &mut NekoUITree) {
        tree.set_var("has-selection", self.selection.is_some());
        tree.set_var("has-clipboard", self.copied.is_some());
        tree.set_var("pasting", self.is_pasting());
        tree.set_var(
            "paste-panel",
            self.paste
                .as_ref()
                .is_some_and(|paste| paste.phase != Phase::Following && !paste.immediate),
        );
        tree.set_var(
            "moving",
            self.paste
                .as_ref()
                .is_some_and(|paste| matches!(paste.phase, Phase::Move { .. })),
        );
        tree.set_var(
            "paste-info",
            self.paste.as_ref().map(Paste::info).unwrap_or_default(),
        );
    }
}

async fn save_dialog() -> Option<PathBuf> {
    let file = AsyncFileDialog::new()
        .set_title("Save Schematic")
        .add_filter("Schematics", &[EXTENSION])
        .set_file_name(format!("selection.{EXTENSION}"))
        .save_file()
        .await?;
    let mut path = file.path().to_path_buf();
    if path.extension().is_none() {
        path.set_extension(EXTENSION);
    }
    Some(path)
}

async fn open_dialog() -> Option<PathBuf> {
    let file = AsyncFileDialog::new()
        .set_title("Load Schematic")
        .add_filter("Schematics", &[EXTENSION])
        .add_filter("All files", &["*"])
        .pick_file()
        .await?;
    Some(file.path().to_path_buf())
}

/// Reads a schematic file and finds its content in the loaded packs.
pub(crate) fn read_schematic(
    path: &std::path::Path,
    registry: &ContentRegistry,
) -> Result<Schematic, String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let file = SchematicFile::decode(&bytes).map_err(|error| error.to_string())?;
    Schematic::from_file(&file, registry).map_err(|error| error.to_string())
}

/// Toolbar actions, keys and the paste panel.
#[allow(clippy::too_many_arguments, reason = "Bevy system parameters")]
pub(crate) fn use_clipboard(
    mut clipboard: ResMut<Clipboard>,
    mut editor: ResMut<Editor>,
    mut commands: Commands,
    mut events: MessageReader<NekoEvent>,
    (mouse, keys, focus): (
        Res<ButtonInput<MouseButton>>,
        Res<ButtonInput<KeyCode>>,
        Res<NekoFocus>,
    ),
    (hover_map, nodes): (Option<Res<HoverMap>>, UiNodes),
    capture: SchematicCapture,
    mut worlds: Query<(&PickableWorld, &mut EditQueue)>,
    mut previews: Query<&mut EditQueue, Without<PickableWorld>>,
    world_cells: WorldCells,
    (registry, builtin): (Res<ContentRegistry>, Res<BuiltinContent>),
    mut toasts: MessageWriter<Toast>,
    (mut gizmo, tools): (ResMut<TransformGizmo>, Res<Tools>),
) {
    // Set again below while there is a selection or paste to show them on.
    gizmo.set_target(None);
    let root = editor.idle_world().filter(|_| !editor.is_busy());
    if clipboard.world != root {
        clipboard.world = root;
        clipboard.selection = None;
        clipboard.cancel_paste(&mut commands);
        clipboard.pending_move = None;
    }

    // File dialogs.
    if let Some((task, _)) = &mut clipboard.export
        && let Some(path) = check_ready(task)
    {
        let (_, bytes) = clipboard.export.take().unwrap();
        if let Some(path) = path {
            editor.status = match std::fs::write(&path, bytes) {
                Ok(()) => format!("Saved {}", path.display()),
                Err(error) => format!("Could not save {}: {error}", path.display()),
            };
        }
    }
    let mut loaded = None;
    if let Some(task) = &mut clipboard.import
        && let Some(path) = check_ready(task)
    {
        clipboard.import = None;
        if let Some(path) = path {
            match read_schematic(&path, &registry) {
                Ok(schematic) => {
                    editor.status = format!("Loaded {}", path.display());
                    loaded = Some(Arc::new(schematic));
                }
                Err(error) => {
                    editor.status = format!("Could not load {}: {error}", path.display());
                }
            }
        }
    }

    let Some(root) = root else {
        events.clear();
        return;
    };
    let Ok((picking, mut queue)) = worlds.get_mut(root) else {
        return;
    };
    if let Some(pending) = &clipboard.pending_move {
        let Some(result) = pending.result.get() else {
            events.clear();
            return;
        };
        match result {
            Ok(()) => {
                clipboard.selection = Some(pending.destination);
                editor.status = "Moved selection".into();
            }
            Err(error) => editor.status = (*error).into(),
        }
        clipboard.pending_move = None;
    }

    let over_ui = pointer_over_ui(hover_map.as_deref(), &nodes) || gizmo.captures_pointer();
    let hovered = picking.hovered.filter(|_| !over_ui);
    let air = builtin.air();
    let cursor = hovered.map(|hit| hit.pos.shift(hit.face));

    // Where a new paste starts: the cell in front of the hovered block, the
    // selection, or where the schematic was copied from.
    let start = |clipboard: &Clipboard, fallback: BlockPos| {
        cursor
            .or(clipboard.selection.map(|selection| selection.min()))
            .unwrap_or(fallback)
    };

    let mut actions: Vec<String> = Vec::new();
    for event in events.read() {
        match &event.value {
            // The clipboard is filled only by the keyboard Copy command.
            Value::String(action) if action.as_ref() != "copy" => actions.push(action.to_string()),
            value => {
                if value.get("name").and_then(Value::as_str) == Some("paste-action")
                    && let Some(action) = value.get("value").and_then(Value::as_str)
                {
                    actions.push(format!("paste-{action}"));
                }
            }
        }
    }
    if focus.entity.is_none() {
        let ctrl = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
        if ctrl && keys.just_pressed(KeyCode::KeyC) {
            actions.push("copy".into());
        }
        if ctrl && keys.just_pressed(KeyCode::KeyV) {
            actions.push("paste".into());
        }
        let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        if !ctrl
            && !shift
            && !keys.any_pressed([
                KeyCode::AltLeft,
                KeyCode::AltRight,
                KeyCode::SuperLeft,
                KeyCode::SuperRight,
            ])
            && keys.just_pressed(KeyCode::KeyG)
        {
            actions.push("move-selection".into());
        }
        let undo_paste =
            clipboard.is_pasting() && ctrl && !shift && keys.just_pressed(KeyCode::KeyZ);
        if keys.just_pressed(KeyCode::Escape) || undo_paste {
            actions.push(if clipboard.is_pasting() {
                "paste-cancel".into()
            } else {
                "deselect".into()
            });
        }
        if let Some(paste) = &clipboard.paste
            && keys.just_pressed(KeyCode::Enter)
        {
            actions.push(
                if paste.phase == Phase::Following {
                    "paste"
                } else {
                    "paste-apply"
                }
                .into(),
            );
        }
    }
    // The selection's handles move it at once: they start a move that is
    // confirmed below, after a drag ends.
    let gizmo_actions =
        gizmo.take_actions(|kind| matches!(kind, GizmoKind::Selection | GizmoKind::Paste));
    if !gizmo_actions.is_empty() && clipboard.paste.is_none() && clipboard.selection.is_some() {
        actions.push("gizmo-move".into());
    }
    if let Some(schematic) = loaded {
        let origin = start(&clipboard, BlockPos::default());
        clipboard.start_paste(schematic, origin, Phase::Paste, &mut commands);
    }

    for action in actions {
        match action.as_str() {
            "copy" | "move-selection" | "gizmo-move" | "save-schematic"
                if clipboard
                    .paste
                    .as_ref()
                    .is_none_or(|paste| paste.phase == Phase::Following && action == "copy") =>
            {
                let Some(selection) = clipboard.selection else {
                    editor.status = "Select a box in Select mode first".into();
                    continue;
                };
                let moving = matches!(action.as_str(), "move-selection" | "gizmo-move");
                if moving && !queue.is_idle() {
                    editor.status = "Wait for the current edit before moving the selection".into();
                    continue;
                }
                let Some(schematic) = capture.capture(root, selection) else {
                    editor.status = "The selection is too large to copy".into();
                    continue;
                };
                if action == "save-schematic" {
                    if clipboard.has_dialog() {
                        continue;
                    }
                    match schematic.to_file(&registry).and_then(|file| file.encode()) {
                        Ok(bytes) => {
                            let task = IoTaskPool::get().spawn(save_dialog());
                            clipboard.export = Some((task, bytes));
                        }
                        Err(error) => editor.status = format!("Could not save: {error}"),
                    }
                    continue;
                }
                if moving {
                    if schematic.cells().any(|(_, _, marker)| marker.is_some()) {
                        editor.status =
                            "Load all selected chunks before moving the selection".into();
                        continue;
                    }
                    let actor_cells: usize = schematic
                        .actors()
                        .iter()
                        .map(|actor| {
                            actor
                                .size
                                .to_array()
                                .into_iter()
                                .map(|length| length as usize)
                                .product::<usize>()
                        })
                        .sum();
                    if world_cells.actor_cells(root, selection) != actor_cells {
                        editor.status =
                            "Select the whole footprint of each fixed actor to move it".into();
                        continue;
                    }
                    clipboard.start_paste(
                        Arc::new(schematic),
                        selection.min(),
                        Phase::Move {
                            source: selection,
                            history: queue.history_state(),
                        },
                        &mut commands,
                    );
                    if let Some(paste) = &mut clipboard.paste {
                        paste.immediate = action == "gizmo-move";
                    }
                } else {
                    let schematic = Arc::new(schematic);
                    let origin = start(&clipboard, selection.min());
                    clipboard.copied = Some((schematic.clone(), selection.min()));
                    clipboard.start_paste(schematic, origin, Phase::Following, &mut commands);
                    editor.status = "Click or press Ctrl+V to position the copy".into();
                    toasts.write(Toast("Copied".into()));
                }
            }
            "paste" => match &mut clipboard.paste {
                Some(paste) if paste.phase == Phase::Following => {
                    if let Some(pos) = cursor {
                        paste.origin = pos;
                    }
                    paste.phase = Phase::Paste;
                }
                Some(_) => {}
                None => match clipboard.copied.clone() {
                    Some((schematic, from)) => {
                        let origin = start(&clipboard, from);
                        clipboard.start_paste(schematic, origin, Phase::Paste, &mut commands);
                    }
                    None => editor.status = "Nothing copied".into(),
                },
            },
            "load-schematic" if !clipboard.has_dialog() && clipboard.paste.is_none() => {
                clipboard.import = Some(IoTaskPool::get().spawn(open_dialog()));
            }
            "deselect" => clipboard.selection = None,
            "paste-cancel" => clipboard.cancel_paste(&mut commands),
            "paste-apply" => {
                apply_paste(&mut clipboard, &mut queue, air, &mut editor, &mut commands);
            }
            action => {
                if let Some(action) = action.strip_prefix("paste-")
                    && let Some(paste) = &mut clipboard.paste
                {
                    paste.apply(action, &world_cells.blocks);
                }
            }
        }
    }

    if let Some(paste) = &mut clipboard.paste
        && paste.phase != Phase::Following
    {
        let blocks = &world_cells.blocks;
        for action in gizmo_actions {
            match action {
                GizmoAction::Move(step) => paste.origin = BlockPos(*paste.origin + step),
                GizmoAction::Turn(axis, turns) => {
                    if !paste.try_transform(|schematic| schematic.turned(axis, turns, blocks)) {
                        editor.status = "Fixed actors only turn around Y".into();
                    }
                }
                GizmoAction::Mirror(axis) => {
                    paste.transform(|schematic| schematic.mirrored(axis, blocks));
                }
            }
        }
    }
    // A move started by the selection's handles is confirmed at once, or
    // when its arrow is let go.
    if let Some(paste) = &clipboard.paste
        && paste.immediate
        && !gizmo.dragging()
    {
        if paste.unmoved() {
            clipboard.cancel_paste(&mut commands);
        } else {
            apply_paste(&mut clipboard, &mut queue, air, &mut editor, &mut commands);
            // A move that cannot be confirmed is left to cancel.
            if let Some(paste) = &mut clipboard.paste {
                paste.immediate = false;
            }
        }
    }

    // A carried copy follows the cursor until it is positioned.
    if let Some(paste) = &mut clipboard.paste
        && let Some(pos) = cursor
    {
        let clicked = mouse.just_pressed(MouseButton::Left);
        if clicked || paste.phase == Phase::Following {
            paste.origin = pos;
        }
        if clicked && paste.phase == Phase::Following {
            paste.phase = Phase::Paste;
        }
    }
    let show_ghost = clipboard
        .paste
        .as_ref()
        .is_some_and(|paste| paste.phase != Phase::Following || cursor.is_some());

    // The preview shows what the paste would write where it is now, once
    // the world's own edits, such as an undo, have run.
    let world_busy = !queue.is_idle();
    let resolve = clipboard.paste.as_mut().and_then(|paste| {
        if !show_ghost || !paste.marked {
            return None;
        }
        if world_busy {
            paste.resolved = None;
        }
        if world_busy || paste.resolved == Some(paste.origin) {
            return None;
        }
        paste.resolved = Some(paste.origin);
        Some(resolve_markers(paste, root, &world_cells, air))
    });
    update_preview(
        &mut clipboard,
        root,
        air,
        resolve,
        show_ghost,
        &mut previews,
        &mut commands,
    );

    // Handles on the paste being positioned, or on the selection in Select
    // mode.
    let selecting = tools.tool == Tool::Brush && tools.mode == ToolMode::Select;
    let target = match &clipboard.paste {
        Some(paste) if paste.phase != Phase::Following => Some((paste.bounds(), GizmoKind::Paste)),
        Some(_) => None,
        None if selecting && clipboard.pending_move.is_none() => clipboard
            .selection
            .map(|selection| (selection, GizmoKind::Selection)),
        None => None,
    };
    gizmo.set_target(target.map(|(bounds, kind)| GizmoTarget {
        world: root,
        bounds,
        kind,
    }));
}

/// Confirms the paste or move being positioned.
fn apply_paste(
    clipboard: &mut Clipboard,
    queue: &mut EditQueue,
    air: &Handle<Block>,
    editor: &mut Editor,
    commands: &mut Commands,
) {
    let Some(paste) = &clipboard.paste else {
        return;
    };
    let edit = PasteSchematic {
        schematic: paste.schematic.clone(),
        origin: paste.origin,
    };
    match paste.phase {
        Phase::Following => return,
        Phase::Move { source, history } => {
            if !queue.is_idle() || queue.history_state() != history {
                editor.status = "The world changed during the move. Cancel and start again.".into();
                return;
            }
            let destination = paste.bounds();
            let result = Arc::new(OnceLock::new());
            queue.push(MoveSelection {
                source,
                destination: edit,
                air: air.clone(),
                result: result.clone(),
            });
            clipboard.pending_move = Some(PendingMove {
                destination,
                result,
            });
        }
        Phase::Paste => {
            let size = paste.schematic.size();
            editor.status = format!("Pasted {} x {} x {} blocks", size.x, size.y, size.z);
            queue.push(edit);
        }
    }
    clipboard.cancel_paste(commands);
}

struct PendingMove {
    destination: BlockBox,
    result: Arc<OnceLock<Result<(), &'static str>>>,
}

/// Uses one writer so an overlapping cell keeps its original value in history.
struct MoveSelection {
    source: BlockBox,
    destination: PasteSchematic,
    air: Handle<Block>,
    result: Arc<OnceLock<Result<(), &'static str>>>,
}

impl MoveSelection {
    fn validate(&self, writer: &mut EditWriter) -> Result<(), &'static str> {
        let destination = self.destination.bounds();
        if writer.limit().is_some_and(|limit| {
            [self.source, destination]
                .iter()
                .any(|bounds| !limit.contains(bounds.min()) || !limit.contains(bounds.max()))
        }) {
            return Err("Cannot move the selection outside the world bounds");
        }
        if self
            .source
            .chunks()
            .chain(destination.chunks())
            .any(|chunk| writer.get_block(BlockPos(*chunk * 16)).is_none())
        {
            return Err("Cannot move the selection into unavailable chunks");
        }
        let actors = writer.fixed_types();
        if self.destination.schematic.actors().iter().any(|actor| {
            actors
                .marker(&actor.actor)
                .and_then(|block| actors.size(block))
                .is_none_or(|size| actor.rotation.size(size) != actor.size)
        }) {
            return Err("A fixed actor's footprint changed. Cancel and reselect the source.");
        }
        Ok(())
    }
}

impl Edit for MoveSelection {
    fn chunks(&self, context: &EditContext) -> Vec<ChunkPos> {
        let mut chunks = self.destination.chunks(context);
        chunks.extend(self.source.chunks());
        chunks.sort_by_key(|chunk| chunk.to_array());
        chunks.dedup();
        chunks
    }

    fn apply(&self, writer: &mut EditWriter) {
        let result = self.validate(writer);
        if result.is_ok() {
            for pos in self.source.blocks() {
                writer.remove_fixed_actor(pos);
                writer.set_block(pos, &self.air);
            }
            self.destination.apply(writer);
        }
        let _ = self.result.set(result);
    }
}

/// What the tools see of a world's cells.
#[derive(SystemParam)]
pub(crate) struct WorldCells<'w, 's> {
    worlds: Query<'w, 's, &'static BWorld>,
    chunks: Query<'w, 's, &'static BChunk>,
    blocks: Res<'w, Assets<Block>>,
}

impl WorldCells<'_, '_> {
    fn actor_cells(&self, world: Entity, bounds: BlockBox) -> usize {
        let Ok(world) = self.worlds.get(world) else {
            return 0;
        };
        bounds
            .chunks()
            .filter_map(|pos| {
                let chunk = self.chunks.get(world.get_chunk(pos)?).ok()?;
                Some((chunk, bounds.intersect_chunk(pos)?))
            })
            .map(|(chunk, area)| {
                area.blocks()
                    .filter(|pos| chunk.get_fixed_actor(pos.local_pos()).is_some())
                    .count()
            })
            .sum()
    }

    /// What a schematic marker sees of a cell, with `air` as the air block.
    fn state(&self, world: Entity, pos: BlockPos, air: &Handle<Block>) -> Option<CellState> {
        let chunk = self.worlds.get(world).ok()?.get_chunk(pos.chunk_pos())?;
        let chunk = self.chunks.get(chunk).ok()?;
        if chunk.get_fixed_actor(pos.local_pos()).is_some() {
            return Some(CellState::FIXED_ACTOR);
        }
        let block = chunk.get_block(pos.local_pos());
        Some(CellState {
            solid: self.blocks.get(block).is_some_and(|block| block.is_solid()),
            air: block == air,
        })
    }
}

/// Writes cells of a preview world.
/// Composite cells point into the schematic's compositions, the second
/// field.
struct SetCells(
    Vec<(BlockPos, Handle<Block>, u16)>,
    Vec<Vec<(Handle<Block>, u16)>>,
);

impl Edit for SetCells {
    fn chunks(&self, _: &EditContext) -> Vec<ChunkPos> {
        let mut chunks: Vec<ChunkPos> = self.0.iter().map(|(pos, ..)| pos.chunk_pos()).collect();
        chunks.sort_by_key(|chunk| chunk.to_array());
        chunks.dedup();
        chunks
    }

    fn apply(&self, writer: &mut EditWriter) {
        for (pos, block, state) in &self.0 {
            if block == writer.composite() {
                let parts = self.1.get(usize::from(*state)).cloned();
                writer.set_composite(*pos, parts.unwrap_or_default());
            } else {
                writer.set_block_with_state(*pos, block, *state);
            }
        }
    }
}

/// The preview's marked cells for the paste's current spot: air where the
/// marker keeps the world's cell, so the world shows through, and the
/// schematic's block elsewhere.
fn resolve_markers(
    paste: &Paste,
    root: Entity,
    world_cells: &WorldCells,
    air: &Handle<Block>,
) -> SetCells {
    let edit = PasteSchematic {
        schematic: paste.schematic.clone(),
        origin: paste.origin,
    };
    let kept: HashSet<UVec3> = edit
        .kept_cells(|pos| world_cells.state(root, pos, air))
        .into_iter()
        .collect();
    SetCells(
        paste
            .schematic
            .cells_with_states()
            .filter(|(.., marker)| marker.is_some())
            .map(|(pos, block, state, _)| {
                let (shown, state) = if kept.contains(&pos) {
                    (air, 0)
                } else {
                    (block, state)
                };
                (BlockPos(pos.as_ivec3()), shown.clone(), state)
            })
            .collect(),
        paste.schematic.compositions().to_vec(),
    )
}

/// Spawns, moves and rebuilds the preview world, and draws the outlines.
fn update_preview(
    clipboard: &mut Clipboard,
    root: Entity,
    air: &Handle<Block>,
    resolve: Option<SetCells>,
    show_ghost: bool,
    previews: &mut Query<&mut EditQueue, Without<PickableWorld>>,
    commands: &mut Commands,
) {
    let selection = match clipboard.paste.as_ref().map(|paste| paste.phase) {
        Some(Phase::Move { source, .. }) => Some((source, SOURCE_COLOR, None)),
        Some(Phase::Paste) => None,
        _ => clipboard
            .selection
            .map(|bounds| (bounds, SELECT_COLOR, Some(PreviewVolume::Select))),
    };
    match (selection, clipboard.selection_outline) {
        (Some((bounds, color, volume)), outline) => {
            let preview = (
                ShapePreview {
                    world: root,
                    shape: Arc::new(Cuboid(bounds)),
                    color,
                },
                ThickOutline,
            );
            let entity = match outline {
                Some(entity) => {
                    commands.entity(entity).insert(preview);
                    entity
                }
                None => {
                    let entity = commands.spawn(preview).id();
                    clipboard.selection_outline = Some(entity);
                    entity
                }
            };
            if let Some(volume) = volume {
                commands.entity(entity).insert(volume);
            } else {
                commands.entity(entity).remove::<PreviewVolume>();
            }
        }
        (None, Some(entity)) => {
            commands.entity(entity).despawn();
            clipboard.selection_outline = None;
        }
        (None, None) => {}
    }

    let Some(paste) = &mut clipboard.paste else {
        return;
    };
    if paste.rebuild {
        paste.rebuild = false;
        if let Some(preview) = paste.preview.take() {
            commands.entity(preview).despawn();
        }
        paste.preview = Some(spawn_preview(&paste.schematic, air, resolve, commands));
    } else if let Some(resolve) = resolve
        && let Some(mut queue) = paste
            .preview
            .and_then(|preview| previews.get_mut(preview).ok())
    {
        queue.push(resolve);
    }
    let preview = paste.preview.unwrap();
    commands.entity(preview).insert((
        Transform::from_translation(paste.origin.as_vec3()),
        if show_ghost {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        },
    ));
    if !show_ghost {
        if let Some(entity) = paste.outline.take() {
            commands.entity(entity).despawn();
        }
        return;
    }
    let outline = ShapePreview {
        world: preview,
        shape: Arc::new(Cuboid(BlockBox::from_corners(
            BlockPos::default(),
            BlockPos((paste.schematic.size() - UVec3::ONE).as_ivec3()),
        ))),
        color: PASTE_COLOR,
    };
    match paste.outline {
        Some(entity) => {
            commands.entity(entity).insert(outline);
        }
        None => paste.outline = Some(commands.spawn(outline).id()),
    }
}

/// Spawns a world that shows a schematic at its origin, without markers:
/// every cell shows the block it pastes where its marker does not keep the
/// world's. Then `resolve` sets the marked cells. The world has no
/// `PickableWorld`, so the tools see through it.
fn spawn_preview(
    schematic: &Schematic,
    air: &Handle<Block>,
    resolve: Option<SetCells>,
    commands: &mut Commands,
) -> Entity {
    let mut shown = schematic.clone();
    let marked: Vec<UVec3> = shown
        .cells()
        .filter(|(_, _, marker)| marker.is_some())
        .map(|(pos, ..)| pos)
        .collect();
    for pos in marked {
        shown.set_marker(pos, None);
    }
    let edit = PasteSchematic {
        schematic: Arc::new(shown),
        origin: BlockPos::default(),
    };
    let mut queue = EditQueue::default();
    queue.set_history_limit(0);
    let world = commands
        .spawn((GhostWorld, BWorld::default(), Visibility::default()))
        .id();
    let bounds = edit.bounds();
    for chunk in bounds.chunks() {
        commands.spawn((
            ChildOf(world),
            BChunk::new(chunk, air.clone()),
            RenderedChunk::default(),
        ));
    }
    queue.push(edit);
    if let Some(resolve) = resolve {
        queue.push(resolve);
    }
    commands.entity(world).insert(queue);
    world
}

/// Writes the clipboard's state to the toolbar's variables.
pub(crate) fn show_clipboard(clipboard: Res<Clipboard>, mut toolbar: Single<&mut NekoUITree>) {
    if clipboard.is_changed() {
        clipboard.show(&mut toolbar);
    }
}

#[cfg(test)]
mod tests {
    use bones_cubed::block::models::BlockModel;
    use bones_cubed::block::rotation::BlockRotation;

    use super::*;

    #[test]
    fn buttons_move_turn_and_mirror_the_paste() {
        let mut blocks = Assets::default();
        let block =
            blocks.add(Block::new("Turnable", BlockModel::Empty).with_rotation(BlockRotation::Y));
        let mut paste = Paste::new(
            Arc::new(Schematic::new(UVec3::new(4, 2, 2), block.clone())),
            BlockPos::new(10, 5, 10),
            Phase::Paste,
        );
        for action in ["x+", "x+", "y-", "z+"] {
            assert!(paste.apply(action, &blocks));
        }
        assert_eq!(paste.origin, BlockPos::new(12, 4, 11));
        assert!(!paste.apply("jump", &blocks));

        // Turning keeps the center: 4 wide by 2 deep becomes 2 by 4.
        paste.rebuild = false;
        assert!(paste.apply("rotate-left", &blocks));
        assert!(paste.rebuild);
        assert_eq!(paste.schematic.size(), UVec3::new(2, 2, 4));
        assert_eq!(paste.origin, BlockPos::new(13, 4, 10));
        assert_eq!(
            paste.schematic.block_with_state(UVec3::ZERO),
            Some((&block, 3))
        );
        assert!(paste.apply("rotate-right", &blocks));
        assert_eq!(paste.schematic.size(), UVec3::new(4, 2, 2));
        assert_eq!(
            paste.schematic.block_with_state(UVec3::ZERO),
            Some((&block, 0))
        );
        assert_eq!(paste.origin, BlockPos::new(12, 4, 11));

        assert!(paste.apply("mirror-x", &blocks));
        assert_eq!(
            paste.origin,
            BlockPos::new(12, 4, 11),
            "mirroring stays put"
        );
        assert_eq!(
            paste.bounds(),
            BlockBox::from_corners(BlockPos::new(12, 4, 11), BlockPos::new(15, 5, 12))
        );
        assert_eq!(paste.info(), "At 12, 4, 11  |  4 x 2 x 2 blocks");
    }
}
