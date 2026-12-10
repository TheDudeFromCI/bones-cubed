//! Selections, the clipboard, and pasting schematics.
//!
//! A paste is shown as a temporary second world, the preview, before it is
//! applied. Its buttons move, turn and mirror it; clicking a block moves it
//! there. Applying it despawns the preview and queues one
//! [`PasteSchematic`] edit on the open world.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use bevy::ecs::system::SystemParam;
use bevy::picking::hover::HoverMap;
use bevy::prelude::*;
use bevy::tasks::futures::check_ready;
use bevy::tasks::{IoTaskPool, Task};
use bones_cubed::block::asset::Block;
use bones_cubed::edit::edit::{Edit, EditContext};
use bones_cubed::edit::gizmos::{ShapePreview, ThickOutline};
use bones_cubed::edit::queue::EditQueue;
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
use crate::preview_volume::{PreviewVolume, SELECT_COLOR};
use crate::tools::{UiNodes, pointer_over_ui};

const PASTE_COLOR: Color = Color::srgb(0.45, 1.0, 0.55);

/// A schematic being lined up before it is pasted.
pub(crate) struct Paste {
    /// The schematic as it will be pasted, turned and mirrored.
    schematic: Arc<Schematic>,
    /// Where its minimum corner goes.
    origin: BlockPos,
    /// The temporary world that shows it.
    preview: Option<Entity>,
    /// The outline of its box.
    outline: Option<Entity>,
    /// The preview's blocks must be rebuilt.
    rebuild: bool,
    /// Where the preview's marked cells were last worked out for.
    resolved: Option<BlockPos>,
}

impl Paste {
    fn new(schematic: Arc<Schematic>, origin: BlockPos) -> Self {
        Self {
            schematic,
            origin,
            preview: None,
            outline: None,
            rebuild: true,
            resolved: None,
        }
    }

    /// The world box the paste covers.
    #[cfg(test)]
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
    pub(crate) paste: Option<Paste>,
    /// A save dialog, with the file's bytes.
    export: Option<(Task<Option<PathBuf>>, Vec<u8>)>,
    /// An open dialog.
    import: Option<Task<Option<PathBuf>>>,
}

impl Clipboard {
    /// Whether a paste is being lined up. The tools are off meanwhile.
    pub(crate) fn is_pasting(&self) -> bool {
        self.paste.is_some()
    }

    fn has_dialog(&self) -> bool {
        self.export.is_some() || self.import.is_some()
    }

    /// Starts lining up a paste at `origin`.
    fn start_paste(
        &mut self,
        schematic: Arc<Schematic>,
        origin: BlockPos,
        commands: &mut Commands,
    ) {
        self.cancel_paste(commands);
        self.paste = Some(Paste::new(schematic, origin));
    }

    /// Starts lining up a paste without a copied schematic.
    #[cfg(test)]
    pub(crate) fn paste_for_test(&mut self, schematic: Arc<Schematic>, origin: BlockPos) {
        self.paste = Some(Paste::new(schematic, origin));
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
        tree.set_var("pasting", self.paste.is_some());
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
) {
    let root = editor.idle_world().filter(|_| !editor.is_busy());
    if clipboard.world != root {
        clipboard.world = root;
        clipboard.selection = None;
        clipboard.cancel_paste(&mut commands);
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
    let over_ui = pointer_over_ui(hover_map.as_deref(), &nodes);
    let hovered = picking.hovered.filter(|_| !over_ui);
    let air = builtin.air();

    // Where a new paste starts: the cell in front of the hovered block, the
    // selection, or where the schematic was copied from.
    let start = |clipboard: &Clipboard, fallback: BlockPos| {
        hovered
            .map(|hovered| hovered.pos.shift(hovered.face))
            .or(clipboard.selection.map(|selection| selection.min()))
            .unwrap_or(fallback)
    };

    let mut actions: Vec<String> = Vec::new();
    for event in events.read() {
        match &event.value {
            Value::String(action) => actions.push(action.to_string()),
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
        if ctrl && keys.just_pressed(KeyCode::KeyX) {
            actions.push("cut".into());
        }
        if ctrl && keys.just_pressed(KeyCode::KeyV) {
            actions.push("paste".into());
        }
        let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        let undo_paste =
            clipboard.is_pasting() && ctrl && !shift && keys.just_pressed(KeyCode::KeyZ);
        if keys.just_pressed(KeyCode::Escape) || undo_paste {
            actions.push(if clipboard.is_pasting() {
                "paste-cancel".into()
            } else {
                "deselect".into()
            });
        }
        if clipboard.is_pasting() && keys.just_pressed(KeyCode::Enter) {
            actions.push("paste-apply".into());
        }
    }
    if let Some(schematic) = loaded {
        let origin = start(&clipboard, BlockPos::default());
        clipboard.copied = Some((schematic.clone(), origin));
        clipboard.start_paste(schematic, origin, &mut commands);
    }

    for action in actions {
        match action.as_str() {
            "copy" | "cut" | "save-schematic" => {
                let Some(selection) = clipboard.selection else {
                    editor.status = "Select a box in Select mode first".into();
                    continue;
                };
                let Some(schematic) = capture.capture(root, selection) else {
                    editor.status = "The selection is too large to copy".into();
                    continue;
                };
                let size = selection.size();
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
                clipboard.copied = Some((Arc::new(schematic), selection.min()));
                if action == "cut" {
                    // Pasting air clears the box, fixed actors included.
                    queue.push(PasteSchematic {
                        schematic: Arc::new(Schematic::new(size, air.clone())),
                        origin: selection.min(),
                    });
                    editor.status = format!("Cut {} x {} x {} blocks", size.x, size.y, size.z);
                } else {
                    editor.status = format!("Copied {} x {} x {} blocks", size.x, size.y, size.z);
                }
            }
            "paste" => match clipboard.copied.clone() {
                Some((schematic, from)) => {
                    let origin = start(&clipboard, from);
                    clipboard.start_paste(schematic, origin, &mut commands);
                }
                None => editor.status = "Copy a selection first".into(),
            },
            "load-schematic" if !clipboard.has_dialog() => {
                clipboard.import = Some(IoTaskPool::get().spawn(open_dialog()));
            }
            "deselect" => clipboard.selection = None,
            "paste-cancel" => clipboard.cancel_paste(&mut commands),
            "paste-apply" => {
                let Some(paste) = &clipboard.paste else {
                    continue;
                };
                let edit = PasteSchematic {
                    schematic: paste.schematic.clone(),
                    origin: paste.origin,
                };
                let size = paste.schematic.size();
                editor.status = format!("Pasted {} x {} x {} blocks", size.x, size.y, size.z);
                queue.push(edit);
                clipboard.cancel_paste(&mut commands);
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

    // Clicking a block moves the paste in front of it.
    if let Some(paste) = &mut clipboard.paste
        && let Some(hovered) = hovered
        && mouse.just_pressed(MouseButton::Left)
    {
        paste.origin = hovered.pos.shift(hovered.face);
    }

    // The preview shows what the paste would write where it is now, once
    // the world's own edits, such as an undo, have run.
    let world_busy = !queue.is_idle();
    let resolve = clipboard.paste.as_mut().and_then(|paste| {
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
        &mut previews,
        &mut commands,
    );
}

/// What the tools see of a world's cells.
#[derive(SystemParam)]
pub(crate) struct WorldCells<'w, 's> {
    worlds: Query<'w, 's, &'static BWorld>,
    chunks: Query<'w, 's, &'static BChunk>,
    blocks: Res<'w, Assets<Block>>,
}

impl WorldCells<'_, '_> {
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
    previews: &mut Query<&mut EditQueue, Without<PickableWorld>>,
    commands: &mut Commands,
) {
    let selection = clipboard.selection.filter(|_| clipboard.paste.is_none());
    match (selection, clipboard.selection_outline) {
        (Some(bounds), outline) => {
            let preview = (
                ShapePreview {
                    world: root,
                    shape: Arc::new(Cuboid(bounds)),
                    color: SELECT_COLOR,
                },
                ThickOutline,
                PreviewVolume::Select,
            );
            match outline {
                Some(entity) => {
                    commands.entity(entity).insert(preview);
                }
                None => clipboard.selection_outline = Some(commands.spawn(preview).id()),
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
    commands
        .entity(preview)
        .insert(Transform::from_translation(paste.origin.as_vec3()));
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
        .spawn((BWorld::default(), Visibility::default()))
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
