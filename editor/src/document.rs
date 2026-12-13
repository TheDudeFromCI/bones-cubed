use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bevy::app::AppExit;
use bevy::prelude::*;
use bevy::tasks::futures::check_ready;
use bevy::tasks::{IoTaskPool, Task};
use bevy::window::WindowCloseRequested;
use bones_cubed::edit::queue::EditQueue;
use bones_cubed::schematic::format::EXTENSION as SCHEMATIC_EXTENSION;
use bones_cubed::sqlite::{
    EXTENSION as WORLD_EXTENSION,
    RequestId,
    SqliteWorld,
    Unsaved,
    WorldFileEvent,
};
use bones_cubed::world::builtin::BuiltinContent;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::generator::WorldGenerator;
use bones_cubed::world::pack::{ContentRegistry, Pack};
use bones_cubed::world::picking::PickableWorld;
use bones_cubed::world::pos::ChunkPos;
use bones_cubed::world::world::BWorld;
use neko_maid::prelude::*;
use rfd::AsyncFileDialog;

use crate::new_world::{NewWorld, pack_blocks};
use crate::options::Options;
use crate::recent::RecentFiles;
use crate::schematic_doc::{Layer, SchematicDocument, open_schematic};
use crate::{EditorAssets, camera_transform, orbit_camera};

const MAX_IN_FLIGHT: usize = 32;
const WORLD_EXTENSIONS: [&str; 5] = [WORLD_EXTENSION, "sqlite", "sqlite3", "db", "world"];

/// The panel shown under the toolbar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Dialog {
    None,
    NewWorld,
    /// The open world's manifest lacks these loaded packs.
    UnlistedPacks(Vec<String>),
    /// The open document has unsaved changes, and another one is opening or
    /// the editor is closing.
    Unsaved,
    /// The open world's settings.
    Settings,
    /// Counts of the open document's chunks and blocks.
    Stats,
    /// The recently opened files.
    Recent,
    /// The keyboard and mouse shortcuts.
    Hotkeys,
}

impl Dialog {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Dialog::None => "",
            Dialog::NewWorld => "new-world",
            Dialog::UnlistedPacks(_) => "unlisted-packs",
            Dialog::Unsaved => "unsaved",
            Dialog::Settings => "settings",
            Dialog::Stats => "stats",
            Dialog::Recent => "recent",
            Dialog::Hotkeys => "hotkeys",
        }
    }
}

#[derive(Resource)]
pub(crate) struct Editor {
    camera: Entity,
    pub(crate) active_world: Option<Entity>,
    file_dialog: Option<Task<Option<Selection>>>,
    closing: Option<ClosingWorld>,
    pending: Option<PendingWorld>,
    pub(crate) dialog: Dialog,
    pub(crate) new_world: NewWorld,
    /// The floor blocks the new world dialog offers.
    pub(crate) floor_blocks: Vec<String>,
    pub(crate) world_name: String,
    pub(crate) status: String,
    warning: Option<(String, std::time::Duration)>,
    /// The open document is a schematic file, not a world file.
    pub(crate) schematic: Option<SchematicDocument>,
    /// The open document has changes that are not saved.
    pub(crate) modified: bool,
    /// What happens once the unsaved changes dialog is answered.
    next: Option<Next>,
    /// The answer to the unsaved changes dialog.
    answer: Option<Answer>,
    /// The open schematic should be saved. Set by the unsaved changes
    /// dialog; the schematic document saves and clears it.
    pub(crate) save_schematic: bool,
    /// What happens once the open schematic is saved. Cleared if the save
    /// fails.
    pub(crate) after_save: Option<Next>,
    /// The window was asked to close.
    quit_requested: bool,
    /// A recent file to open.
    open_request: Option<PathBuf>,
    /// The recently opened files.
    pub(crate) recent: RecentFiles,
}

impl Editor {
    pub(crate) fn new(camera: Entity) -> Self {
        Self {
            camera,
            active_world: None,
            file_dialog: None,
            closing: None,
            pending: None,
            dialog: Dialog::None,
            new_world: NewWorld::default(),
            floor_blocks: Vec::new(),
            world_name: "No world open".into(),
            status: String::new(),
            warning: None,
            schematic: None,
            modified: false,
            next: None,
            answer: None,
            save_schematic: false,
            after_save: None,
            quit_requested: false,
            open_request: None,
            recent: RecentFiles::default(),
        }
    }

    pub(crate) fn warn(&mut self, message: impl Into<String>, now: std::time::Duration) {
        self.warning = Some((message.into(), now + std::time::Duration::from_secs(4)));
    }

    pub(crate) fn warning(&self, now: std::time::Duration) -> &str {
        self.warning
            .as_ref()
            .filter(|(_, expires)| now < *expires)
            .map_or("", |(message, _)| message)
    }

    pub(crate) fn camera(&self) -> Entity {
        self.camera
    }

    /// The open world, unless it is closing or another world is opening.
    /// For a schematic, its block world, once it is filled.
    pub(crate) fn idle_world(&self) -> Option<Entity> {
        self.active_world.filter(|_| {
            self.closing.is_none()
                && self.pending.is_none()
                && !self.schematic.as_ref().is_some_and(|doc| doc.filling)
        })
    }

    /// The world the tools edit: the idle world, or a schematic's marker
    /// world while its markers layer is shown.
    pub(crate) fn edit_world(&self) -> Option<Entity> {
        let root = self.idle_world()?;
        match &self.schematic {
            Some(doc) if doc.layer == Layer::Markers => Some(doc.markers),
            _ => Some(root),
        }
    }

    /// Whether a world is being chosen, opened or closed. The toolbar's
    /// buttons are disabled meanwhile.
    pub(crate) fn is_busy(&self) -> bool {
        self.file_dialog.is_some()
            || self.closing.is_some()
            || self.pending.is_some()
            || self.dialog != Dialog::None
            || self.answer.is_some()
            || self.after_save.is_some()
            || self.quit_requested
            || self.open_request.is_some()
    }
}

/// What happens once the open document is closed.
pub(crate) enum Next {
    /// Opens or creates a world or schematic.
    Open(Selection),
    /// Closes the editor.
    Quit,
}

/// The answers to the unsaved changes dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Save,
    Discard,
    Cancel,
}

pub(crate) struct Selection {
    path: PathBuf,
    /// Settings of a world to create, or `None` to open an existing one.
    create: Option<NewWorld>,
}

/// The open world is closing before the selected one opens, or the editor
/// closes.
struct ClosingWorld {
    request: RequestId,
    next: Next,
}

struct PendingWorld {
    root: Entity,
    path: PathBuf,
    chunks: Vec<ChunkPos>,
    in_flight: usize,
    framing: (Vec3, f32),
    create: Option<NewWorld>,
    /// The world opened, and waits for the user to accept that its manifest
    /// lacks some loaded packs.
    confirming: bool,
    /// The answer to the unlisted packs dialog.
    confirmed: Option<bool>,
    /// Set `bones3.lock-chunks` once the new world's chunks exist.
    lock_after_creation: bool,
}

impl PendingWorld {
    fn load_more(&mut self, file: &mut SqliteWorld) {
        while self.in_flight < MAX_IN_FLIGHT {
            let Some(pos) = self.chunks.pop() else { break };
            // A new world creates its chunks; an existing one loads them.
            if self.create.is_some() {
                file.request_chunk(pos);
            } else {
                file.load(pos);
            }
            self.in_flight += 1;
        }
    }

    /// Sets the size, generator and chunk lock of a new world, and lists
    /// its chunks to create.
    fn set_up_new_world(
        &mut self,
        file: &mut SqliteWorld,
        generator: Option<Arc<dyn WorldGenerator>>,
    ) -> Result<(), String> {
        let settings = self.create.as_ref().unwrap();
        let bounds = settings.bounds();
        file.set_bounds(Some(bounds))
            .map_err(|error| error.to_string())?;
        file.set_generator(generator)
            .map_err(|error| error.to_string())?;
        self.chunks = bounds.chunks().collect();
        // Lock last: the world's own chunks are created first.
        if settings.lock_chunks {
            self.lock_after_creation = true;
        }
        Ok(())
    }
}

/// Loaded packs that the world's manifest does not list. Saving their
/// content adds them to it.
fn unlisted_packs(world: &World, file: &SqliteWorld) -> Vec<String> {
    let listed: BTreeSet<&str> = file.manifest_packs().collect();
    let assets = world.resource::<Assets<Pack>>();
    let mut unlisted: Vec<String> = world
        .resource::<EditorAssets>()
        .packs
        .iter()
        .filter_map(|pack| assets.get(pack))
        .map(|pack| pack.name().to_owned())
        .filter(|name| !listed.contains(name.as_str()))
        .collect();
    unlisted.sort();
    unlisted.dedup();
    unlisted
}

/// Handles the toolbar's and dialogs' events.
pub(crate) fn choose_world(
    mut events: MessageReader<NekoEvent>,
    mut editor: ResMut<Editor>,
    mut trees: Query<&mut NekoUITree>,
    packs: Res<Assets<Pack>>,
    registry: Res<ContentRegistry>,
    assets: Res<EditorAssets>,
) {
    for event in events.read() {
        if let (Some(name), Some(value)) = (event.value.get("name"), event.value.get("value")) {
            match (name.as_str(), &editor.dialog) {
                (Some(name), Dialog::NewWorld) => {
                    editor.new_world.apply(name, value);
                }
                (Some("open-recent"), Dialog::Recent) => {
                    if let Some(path) = value.as_str() {
                        editor.dialog = Dialog::None;
                        editor.open_request = Some(PathBuf::from(path));
                    }
                }
                _ => {}
            }
            continue;
        }
        let Value::String(action) = &event.value else {
            continue;
        };
        match (action.as_ref(), &editor.dialog) {
            ("open", Dialog::None) if !editor.is_busy() => {
                editor.status.clear();
                let directory = editor.recent.last_directory();
                editor.file_dialog = Some(IoTaskPool::get().spawn(select_file(None, directory)));
            }
            ("recent", Dialog::None) if !editor.is_busy() => {
                editor.status.clear();
                let files = editor.recent.existing();
                if let Ok(mut tree) = trees.get_mut(event.tree) {
                    tree.set_var(
                        "recent-files",
                        Value::list(files.iter().map(|path| {
                            Value::dict([
                                ("name", Value::from(file_name(path))),
                                ("path", Value::from(path.to_string_lossy().into_owned())),
                            ])
                        })),
                    );
                }
                editor.dialog = Dialog::Recent;
            }
            ("close-panel", Dialog::Recent) => editor.dialog = Dialog::None,
            ("new", Dialog::None) if !editor.is_busy() => {
                editor.status.clear();
                editor.floor_blocks = pack_blocks(&assets.packs, &packs, &registry);
                let blocks = editor.floor_blocks.clone();
                editor.new_world.choose_floor(&blocks);
                if let Ok(mut tree) = trees.get_mut(event.tree) {
                    editor.new_world.show(&mut tree);
                }
                editor.dialog = Dialog::NewWorld;
            }
            ("create", Dialog::NewWorld) => {
                editor.dialog = Dialog::None;
                let settings = editor.new_world.clone();
                let directory = editor.recent.last_directory();
                editor.file_dialog =
                    Some(IoTaskPool::get().spawn(select_file(Some(settings), directory)));
            }
            ("continue", Dialog::UnlistedPacks(_)) | ("cancel", Dialog::UnlistedPacks(_)) => {
                let accepted = action.as_ref() == "continue";
                editor.dialog = Dialog::None;
                if let Some(pending) = &mut editor.pending {
                    pending.confirmed = Some(accepted);
                }
            }
            ("cancel", Dialog::NewWorld) => editor.dialog = Dialog::None,
            ("save-changes" | "discard-changes" | "cancel", Dialog::Unsaved) => {
                editor.dialog = Dialog::None;
                editor.answer = Some(match action.as_ref() {
                    "save-changes" => Answer::Save,
                    "discard-changes" => Answer::Discard,
                    _ => Answer::Cancel,
                });
            }
            _ => {}
        }
    }
}

/// Asks for a file to open, or to create a world in, starting in
/// `directory`.
async fn select_file(create: Option<NewWorld>, directory: Option<PathBuf>) -> Option<Selection> {
    // Zenity 4 rejects filter names with non-ASCII characters, such as
    // "Bones³", and the dialog then fails without showing.
    let dialog = AsyncFileDialog::new();
    // A schematic can be opened, but not created, here.
    let dialog = if create.is_some() {
        dialog.add_filter("World files", &WORLD_EXTENSIONS)
    } else {
        let mut extensions = WORLD_EXTENSIONS.to_vec();
        extensions.push(SCHEMATIC_EXTENSION);
        dialog
            .add_filter("Worlds and schematics", &extensions)
            .add_filter("Schematic files", &[SCHEMATIC_EXTENSION])
    }
    .add_filter("All files", &["*"]);
    let dialog = match directory {
        Some(directory) => dialog.set_directory(directory),
        None => dialog,
    };
    let file = if create.is_some() {
        dialog
            .set_title("Create World")
            .set_file_name(format!("untitled.{WORLD_EXTENSION}"))
            .save_file()
            .await
    } else {
        dialog.set_title("Open World").pick_file().await
    };
    let mut path = file?.path().to_path_buf();
    if create.is_some() {
        add_world_extension(&mut path);
    }
    Some(Selection { path, create })
}

fn add_world_extension(path: &mut PathBuf) {
    if path.extension().is_none() {
        path.set_extension(WORLD_EXTENSION);
    }
}

/// Notes that the window was asked to close. The editor closes once the
/// open document is closed, after asking about unsaved changes.
pub(crate) fn watch_quit(
    mut requests: MessageReader<WindowCloseRequested>,
    mut editor: ResMut<Editor>,
) {
    if requests.read().count() > 0 {
        editor.quit_requested = true;
    }
}

/// Keeps [`Editor::modified`] up to date.
pub(crate) fn track_modified(world: &mut World) {
    let modified = world.resource_scope(|world, editor: Mut<Editor>| is_modified(world, &editor));
    let mut editor = world.resource_mut::<Editor>();
    if editor.modified != modified {
        editor.modified = modified;
    }
}

/// Whether the open document has changes that are not saved.
fn is_modified(world: &mut World, editor: &Editor) -> bool {
    let Some(root) = editor.active_world else {
        return false;
    };
    match &editor.schematic {
        Some(doc) => {
            let state = |entity| world.get::<EditQueue>(entity).map(EditQueue::history_state);
            !doc.filling && doc.history(root, state) != doc.saved
        }
        None => {
            let settings = world
                .get::<SqliteWorld>(root)
                .is_some_and(SqliteWorld::has_unsaved_changes);
            settings
                || world
                    .query_filtered::<(), With<Unsaved>>()
                    .iter(world)
                    .next()
                    .is_some()
        }
    }
}

pub(crate) fn update_document(world: &mut World) {
    if !world.resource::<Editor>().is_busy() {
        return;
    }
    world.resource_scope(|world, mut editor: Mut<Editor>| {
        if std::mem::take(&mut editor.quit_requested) {
            request_quit(world, &mut editor);
        }
        if let Some(answer) = editor.answer.take() {
            answer_unsaved(world, &mut editor, answer);
        }
        // The schematic document saved, or failed to and cleared this.
        if editor.after_save.is_some() && !editor.save_schematic {
            let next = editor.after_save.take().unwrap();
            proceed(world, &mut editor, next);
        }
        if let Some(path) = editor.open_request.take() {
            request(
                world,
                &mut editor,
                Next::Open(Selection { path, create: None }),
            );
        }
        if let Some(selection) = editor.file_dialog.as_mut().and_then(check_ready) {
            editor.file_dialog = None;
            if let Some(selection) = selection {
                request(world, &mut editor, Next::Open(selection));
            }
        }
        if editor.closing.is_some() {
            poll_close(world, &mut editor);
        }
        if editor.pending.is_some() {
            poll_world(world, &mut editor);
        }
    });
}

/// Closes the open document, then does `next`. Asks first if the document
/// has changes that closing it would lose: a schematic's, or a world's
/// without auto-save, which saves them on close.
fn request(world: &mut World, editor: &mut Editor, next: Next) {
    let loses_changes = editor.schematic.is_some() || !world.resource::<Options>().auto_save;
    if loses_changes && is_modified(world, editor) {
        editor.next = Some(next);
        editor.dialog = Dialog::Unsaved;
    } else {
        proceed(world, editor, next);
    }
}

/// The window was asked to close.
fn request_quit(world: &mut World, editor: &mut Editor) {
    if editor.dialog == Dialog::Unsaved || editor.after_save.is_some() {
        // Already asking about, or saving, the open document.
        return;
    }
    if let Some(closing) = &mut editor.closing {
        closing.next = Next::Quit;
        return;
    }
    if editor.pending.is_some() {
        // A world is still opening: nothing in it was changed.
        world.write_message(AppExit::Success);
        return;
    }
    editor.file_dialog = None;
    editor.dialog = Dialog::None;
    request(world, editor, Next::Quit);
}

fn answer_unsaved(world: &mut World, editor: &mut Editor, answer: Answer) {
    let Some(next) = editor.next.take() else {
        return;
    };
    let file = editor
        .active_world
        .and_then(|root| world.get_mut::<SqliteWorld>(root));
    match (answer, file) {
        (Answer::Cancel, _) => editor.status.clear(),
        (Answer::Save, Some(mut file)) => {
            // Closing waits for these saves.
            file.save_world();
            file.save_actors();
            proceed(world, editor, next);
        }
        (Answer::Save, None) => {
            editor.save_schematic = true;
            editor.after_save = Some(next);
        }
        (Answer::Discard, file) => {
            // Without auto-save, closing drops unsaved changes.
            if let Some(mut file) = file {
                file.set_auto_save(None);
            }
            proceed(world, editor, next);
        }
    }
}

/// Closes the open document, if any, then does `next`.
fn proceed(world: &mut World, editor: &mut Editor, next: Next) {
    let file = editor
        .active_world
        .and_then(|root| world.get_mut::<SqliteWorld>(root));
    match file {
        Some(mut file) => {
            editor.status = "Closing world...".into();
            editor.closing = Some(ClosingWorld {
                request: file.close(),
                next,
            });
        }
        None => {
            // A schematic has no file to close.
            if let Some(old) = editor.active_world.take() {
                despawn_world(world, old);
            }
            if let Some(doc) = editor.schematic.take() {
                despawn_world(world, doc.markers);
            }
            editor.world_name = "No world open".into();
            finish(world, editor, next);
        }
    }
}

/// Opens the selected document, or closes the editor, once the open
/// document is closed.
fn finish(world: &mut World, editor: &mut Editor, next: Next) {
    match next {
        Next::Open(selection) => {
            if let Err(error) = open_selection(world, editor, selection) {
                report_error(editor, error);
            }
        }
        Next::Quit => {
            world.write_message(AppExit::Success);
        }
    }
}

fn poll_close(world: &mut World, editor: &mut Editor) {
    let request = editor.closing.as_ref().unwrap().request;
    let root = editor.active_world.unwrap();
    let mut file = world.get_mut::<SqliteWorld>(root).unwrap();
    let mut result = None;
    while let Some(event) = file.poll() {
        if let WorldFileEvent::Closed(id, closed) = event
            && id == request
        {
            result = Some(closed);
            break;
        }
    }
    let Some(result) = result else {
        return;
    };
    let closing = editor.closing.take().unwrap();
    if let Err(error) = result {
        report_error(editor, format!("Could not close the open world: {error}"));
        return;
    }
    if let Some(old) = editor.active_world.take() {
        despawn_world(world, old);
    }
    editor.world_name = "No world open".into();
    finish(world, editor, closing.next);
}

fn open_selection(
    world: &mut World,
    editor: &mut Editor,
    selection: Selection,
) -> Result<(), String> {
    let Selection { path, create } = selection;
    if create.is_none()
        && path
            .extension()
            .is_some_and(|ext| ext == SCHEMATIC_EXTENSION)
    {
        return open_schematic(world, editor, path);
    }
    if create.is_some() {
        // The save dialog already asked before overwriting a file.
        replace_file(&path)
            .map_err(|error| format!("Could not create {}: {error}", path.display()))?;
    }
    let root = world.spawn((BWorld::default(), Visibility::Hidden)).id();
    let pack_options = world.resource::<EditorAssets>().pack_options();
    let file = if create.is_some() {
        SqliteWorld::open_with_options(&path, pack_options)
    } else {
        SqliteWorld::open_existing(&path, pack_options)
    };
    let mut file = match file {
        Ok(file) => file,
        Err(error) => {
            world.despawn(root);
            return Err(format!("Could not open {}: {error}", path.display()));
        }
    };

    file.set_auto_save(world.resource::<Options>().auto_save());
    world.entity_mut(root).insert(file);
    editor.status = if create.is_some() {
        "Creating world..."
    } else {
        "Opening world..."
    }
    .into();
    editor.pending = Some(PendingWorld {
        root,
        path,
        chunks: Vec::new(),
        in_flight: 0,
        framing: frame_chunks(&[]),
        create,
        confirming: false,
        confirmed: None,
        lock_after_creation: false,
    });
    Ok(())
}

/// Empties the file at `path`, or creates it, for a new world. SQLite's
/// journal files of an old world there are deleted, so they are not applied
/// to the new one.
fn replace_file(path: &Path) -> std::io::Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(suffix);
        match std::fs::remove_file(&sidecar) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    Ok(())
}

fn poll_world(world: &mut World, editor: &mut Editor) {
    let pending = editor.pending.as_mut().unwrap();
    if pending.confirming {
        match pending.confirmed.take() {
            None => return,
            Some(true) => {
                pending.confirming = false;
                let mut file = world.get_mut::<SqliteWorld>(pending.root).unwrap();
                pending.load_more(&mut file);
            }
            Some(false) => {
                let pending = editor.pending.take().unwrap();
                // Nothing was loaded or written yet.
                despawn_world(world, pending.root);
                editor.status = format!("Did not open {}", pending.path.display());
                return;
            }
        }
    }
    let generator = match &pending.create {
        Some(settings) => settings.generator(world.resource::<ContentRegistry>()),
        None => Ok(None),
    };
    let unlisted = match &pending.create {
        None => world
            .get::<SqliteWorld>(pending.root)
            .map(|file| unlisted_packs(world, file))
            .unwrap_or_default(),
        Some(_) => Vec::new(),
    };
    let mut file = world.get_mut::<SqliteWorld>(pending.root).unwrap();
    let mut ready = false;
    let mut failure = None;
    while let Some(event) = file.poll() {
        match event {
            WorldFileEvent::Opened(Ok(())) => {
                if pending.create.is_some() {
                    let set_up = generator
                        .clone()
                        .and_then(|generator| pending.set_up_new_world(&mut file, generator));
                    if let Err(error) = set_up {
                        failure = Some(error);
                        break;
                    }
                } else {
                    // The world file's chunk index is read when it opens.
                    pending.chunks = file.chunk_positions().collect();
                }
                pending.framing = frame_chunks(&pending.chunks);
                if unlisted.is_empty() {
                    pending.load_more(&mut file);
                } else {
                    pending.confirming = true;
                    editor.dialog = Dialog::UnlistedPacks(unlisted.clone());
                    editor.status = "Waiting for confirmation...".into();
                    return;
                }
            }
            WorldFileEvent::Loaded(_, Ok(_)) => {
                pending.in_flight -= 1;
                pending.load_more(&mut file);
            }
            WorldFileEvent::Opened(Err(error))
            | WorldFileEvent::Loaded(_, Err(error))
            | WorldFileEvent::FixedActorFailed(_, error) => {
                failure = Some(error.to_string());
                break;
            }
            _ => continue,
        }
        ready = pending.in_flight == 0 && pending.chunks.is_empty();
    }

    if let Some(error) = failure {
        let pending = editor.pending.take().unwrap();
        despawn_world(world, pending.root);
        report_error(
            editor,
            format!("Could not open {}: {error}", pending.path.display()),
        );
    } else if ready {
        let pending = editor.pending.take().unwrap();
        if pending.create.is_some() {
            let mut file = world.get_mut::<SqliteWorld>(pending.root).unwrap();
            if pending.lock_after_creation
                && let Err(error) = file.set_chunks_locked(true)
            {
                warn!("Could not lock the new world's chunks: {error}");
            }
            // Write the new world's settings and chunks right away.
            file.save_world();
        }
        editor.active_world = Some(pending.root);
        let mut queue = EditQueue::default();
        queue.set_history_limit(world.resource::<Options>().history);
        world.entity_mut(pending.root).insert((
            Visibility::Visible,
            queue,
            PickableWorld::default(),
        ));
        let framing = content_framing(world, pending.root).unwrap_or(pending.framing);
        frame_camera(world, editor.camera, framing);
        editor.world_name = file_name(&pending.path);
        editor.recent.add(&pending.path);
        let action = if pending.create.is_some() {
            "Created"
        } else {
            "Opened"
        };
        editor.status = format!("{action} {}", pending.path.display());
    }
}

/// Points the camera at `focus` from `distance` away.
pub(crate) fn frame_camera(world: &mut World, camera: Entity, (focus, distance): (Vec3, f32)) {
    world.entity_mut(camera).insert((
        camera_transform(focus, distance),
        orbit_camera(focus),
        Projection::Perspective(PerspectiveProjection {
            far: (distance * 4.0).max(1000.0),
            ..default()
        }),
    ));
}

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn despawn_world(world: &mut World, root: Entity) {
    world.despawn(root);
}

/// The camera framing of the world's chunks that hold more than air, or
/// `None` if every chunk is empty.
fn content_framing(world: &mut World, root: Entity) -> Option<(Vec3, f32)> {
    let air = world.resource::<BuiltinContent>().air().clone();
    let chunks: Vec<ChunkPos> = world
        .query::<(&BChunk, &ChildOf)>()
        .iter(world)
        .filter(|(chunk, parent)| {
            parent.parent() == root && chunk.block_counts().any(|(block, _)| *block != air)
        })
        .map(|(chunk, _)| chunk.pos())
        .collect();
    (!chunks.is_empty()).then(|| frame_chunks(&chunks))
}

fn frame_chunks(chunks: &[ChunkPos]) -> (Vec3, f32) {
    let Some(first) = chunks.first() else {
        return (Vec3::ZERO, 24.0);
    };
    let mut min = first.as_vec3();
    let mut max = min;
    for chunk in chunks {
        min = min.min(chunk.as_vec3());
        max = max.max(chunk.as_vec3());
    }
    let min = min * 16.0;
    let max = (max + Vec3::ONE) * 16.0;
    ((min + max) * 0.5, ((max - min).length() * 1.4).max(24.0))
}

fn report_error(editor: &mut Editor, message: String) {
    warn!("{message}");
    editor.status = message.lines().take(4).collect::<Vec<_>>().join("\n");
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use bevy::asset::io::AssetSourceBuilder;
    use bevy::asset::{AssetApp, AssetPlugin};
    use bevy::image::{CompressedImageFormats, ImageLoader, ImagePlugin};
    use bevy::mesh::MeshPlugin;
    use bevy::picking::backend::PointerHits;
    use bevy::picking::backend::ray::RayMap;
    use bones_cubed::BonesCubedPlugin;
    use bones_cubed::block::asset::Block;
    use bones_cubed::sqlite::SqliteWorldPlugin;
    use bones_cubed::world::chunk::BChunk;
    use bones_cubed::world::picking::PickableChunk;
    use bones_cubed::world::pos::BlockPos;

    use super::*;
    use crate::PACK_SOURCE;
    use crate::layer_slice::{self, LayerSlice, SliceOf};

    /// A headless editor with the repository's `assets` folder as its packs.
    fn editor() -> App {
        let packs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets");
        let mut app = App::new();
        app.register_asset_source(
            PACK_SOURCE,
            AssetSourceBuilder::platform_default(&packs.to_string_lossy(), None),
        )
        .add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            ImagePlugin::default(),
            MeshPlugin,
            // The `gizmos` feature draws shape previews.
            bevy::gizmos::GizmoPlugin,
            BonesCubedPlugin,
            SqliteWorldPlugin,
        ))
        .init_asset::<StandardMaterial>()
        .add_message::<crate::toast::Toast>()
        .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
        .init_resource::<RayMap>()
        .init_resource::<LayerSlice>()
        .init_resource::<crate::tools::Tools>()
        .init_resource::<crate::bookmarks::Bookmarks>()
        .init_resource::<crate::transform_gizmo::TransformGizmo>()
        .init_gizmo_group::<crate::transform_gizmo::TransformGizmos>()
        .add_message::<PointerHits>()
        .add_observer(crate::tools::make_chunks_pickable)
        .add_systems(Update, update_document);
        let pack: Handle<Pack> = app
            .world()
            .resource::<AssetServer>()
            .load(format!("{PACK_SOURCE}://terrain/terrain.pack"));
        app.insert_resource(EditorAssets {
            packs: vec![pack.clone()],
        })
        .insert_resource(Options {
            packs,
            auto_save: false,
            history: 16,
        });
        let camera = app.world_mut().spawn_empty().id();
        app.insert_resource(Editor::new(camera));
        wait(&mut app, "terrain pack", |world| {
            world.resource::<ContentRegistry>().contains_pack("terrain")
        });
        app
    }

    fn wait(app: &mut App, what: &str, done: impl Fn(&mut World) -> bool) {
        let start = Instant::now();
        while !done(app.world_mut()) {
            app.update();
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "timed out: {what}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn select(app: &mut App, path: &Path, create: Option<NewWorld>) {
        app.world_mut()
            .resource_scope(|world, mut editor: Mut<Editor>| {
                request(
                    world,
                    &mut editor,
                    Next::Open(Selection {
                        path: path.to_owned(),
                        create,
                    }),
                );
            });
    }

    fn settled(world: &mut World) -> bool {
        let editor = world.resource::<Editor>();
        editor.pending.is_none() && editor.closing.is_none() || editor.dialog != Dialog::None
    }

    fn open_world(app: &mut App) -> Entity {
        let editor = app.world().resource::<Editor>();
        editor
            .active_world
            .unwrap_or_else(|| panic!("no world open: {}", editor.status))
    }

    fn block_at(app: &App, root: Entity, pos: BlockPos) -> Handle<Block> {
        block_state_at(app, root, pos).0
    }

    fn block_state_at(app: &App, root: Entity, pos: BlockPos) -> (Handle<Block>, u16) {
        let (block, state) = chunk_at(app, root, pos).get_block_with_state(pos.local_pos());
        (block.clone(), state)
    }

    fn chunk_at(app: &App, root: Entity, pos: BlockPos) -> &BChunk {
        let chunk = app
            .world()
            .get::<BWorld>(root)
            .unwrap()
            .get_chunk(pos.chunk_pos())
            .unwrap();
        app.world().get::<BChunk>(chunk).unwrap()
    }

    fn chunk_count(app: &App, root: Entity) -> usize {
        let world = app.world().get::<BWorld>(root).unwrap();
        NewWorld {
            size: UVec3::new(3, 1, 2),
            ..default()
        }
        .bounds()
        .chunks()
        .filter(|pos| world.get_chunk(*pos).is_some())
        .count()
    }

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bones-cubed-editor-{}",
            bones_cubed::actor::ActorUuid::default().0
        ));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    fn slice_editor() -> App {
        use bones_cubed::world::WorldSystemSets;

        let mut app = editor();
        app.init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<neko_maid::NekoFocus>()
            .add_message::<NekoEvent>()
            .add_systems(
                Update,
                (
                    layer_slice::controls.after(update_document),
                    layer_slice::sync
                        .after(WorldSystemSets::SyncFixedActors)
                        .before(WorldSystemSets::FindDirtyChunks),
                    layer_slice::forward_hover.after(WorldSystemSets::UpdateHover),
                )
                    .chain(),
            );
        app
    }

    fn emit_toolbar(app: &mut App, value: Value) {
        app.world_mut().write_message(NekoEvent {
            tree: Entity::PLACEHOLDER,
            element: None,
            value,
        });
    }

    fn slice_height(app: &mut App, height: i32) {
        emit_toolbar(
            app,
            Value::dict([
                ("name", Value::from("slice-height")),
                ("value", Value::from(f64::from(height))),
            ]),
        );
        app.update();
    }

    fn init_tool_input(app: &mut App) {
        app.init_resource::<crate::palette::Palette>()
            .init_resource::<crate::tools::Tools>()
            .init_resource::<crate::clipboard::Clipboard>()
            .init_resource::<neko_maid::NekoFocus>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_message::<bevy::input::mouse::MouseWheel>();
    }

    fn tool_frame(
        app: &mut App,
        system: bevy::ecs::system::SystemId,
        root: Entity,
        pos: BlockPos,
        mouse_pressed: Option<bool>,
    ) {
        use bones_cubed::world::picking::HoveredBlock;
        use bones_cubed::world::pos::BlockFace;

        let ecs = app.world_mut();
        ecs.get_mut::<PickableWorld>(root).unwrap().hovered = Some(HoveredBlock {
            pos,
            face: BlockFace::Top,
        });
        let mut mouse = ecs.resource_mut::<ButtonInput<MouseButton>>();
        match mouse_pressed {
            Some(true) => mouse.press(MouseButton::Left),
            Some(false) => mouse.release(MouseButton::Left),
            None => {}
        }
        ecs.run_system(system).unwrap();
        ecs.resource_mut::<ButtonInput<MouseButton>>().clear();
    }

    fn tool_test_world() -> (App, PathBuf, Entity) {
        let dir = temp_dir();
        let mut app = editor();
        init_tool_input(&mut app);
        app.add_message::<NekoEvent>();
        select(
            &mut app,
            &dir.join("tools.b3world"),
            Some(NewWorld {
                size: UVec3::new(2, 1, 1),
                floor_height: 1,
                floor: Some("<block:terrain:grass>".into()),
                ..default()
            }),
        );
        wait(&mut app, "new world", settled);
        let root = open_world(&mut app);
        (app, dir, root)
    }

    fn inspect_action(
        app: &mut App,
        system: bevy::ecs::system::SystemId,
        name: &str,
        value: Value,
    ) {
        emit_toolbar(
            app,
            Value::dict([("name", Value::from(name)), ("value", value)]),
        );
        app.world_mut().run_system(system).unwrap();
    }

    fn inspect_click(
        app: &mut App,
        system: bevy::ecs::system::SystemId,
        root: Entity,
        pos: BlockPos,
    ) {
        tool_frame(app, system, root, pos, Some(true));
        tool_frame(app, system, root, pos, Some(false));
        finish_edits(app, root);
        app.world_mut().run_system(system).unwrap();
    }

    /// Inspects `pos` with the Edit block tool and clicks its ring around
    /// `axis`, `turns` times reversed when negative.
    fn inspect_turn(
        app: &mut App,
        system: bevy::ecs::system::SystemId,
        root: Entity,
        pos: BlockPos,
        axis: bones_cubed::block::rotation::RotationAxis,
        turns: i32,
    ) {
        use crate::transform_gizmo::{GizmoAction, GizmoKind, TransformGizmo};

        inspect_click(app, system, root, pos);
        let kind = GizmoKind::Block {
            turn: [true; 3],
            mirror: [true; 3],
        };
        app.world_mut()
            .resource_mut::<TransformGizmo>()
            .push_for_test(kind, GizmoAction::Turn(axis, turns));
        app.world_mut().run_system(system).unwrap();
        finish_edits(app, root);
        app.world_mut().run_system(system).unwrap();
    }

    #[test]
    fn turning_keeps_fixed_actor_identity_and_checks_the_new_footprint() {
        use bones_cubed::actor::ActorUuid;
        use bones_cubed::actor::asset::Actor;
        use bones_cubed::block::rotation::RotationAxis;
        use bones_cubed::edit::edit::{PlaceFixedActor, RegionModify};
        use bones_cubed::world::fixed_actor::{FixedActor, FixedActorRotation, FixedActorTypes};

        use crate::block_inspector::{Inspector, controls};
        use crate::tools::{Tool, Tools};

        let (mut app, dir, root) = tool_test_world();
        app.init_resource::<Inspector>();
        app.world_mut().resource_mut::<Tools>().tool = Tool::EditBlock;
        let system = app.world_mut().register_system(controls);
        let one = BlockPos::new(1, 1, 1);
        let tall = BlockPos::new(3, 1, 1);
        // The wide actor's initial footprint crosses the X chunk boundary.
        let wide = BlockPos::new(-1, 1, 4);
        let original_edge = BlockPos::new(0, 1, 4);
        let blocker = BlockPos::new(-1, 1, 5);
        let grass = block_at(&app, root, BlockPos::default());
        let air = block_at(&app, root, one);
        for (anchor, size) in [
            (one, UVec3::ONE),
            (tall, UVec3::new(1, 2, 1)),
            (wide, UVec3::new(2, 1, 1)),
        ] {
            let actor = app.world().resource::<Assets<Actor>>().reserve_handle();
            let block = app
                .world_mut()
                .resource_scope(|world, mut fixed: Mut<FixedActorTypes>| {
                    fixed.register_sized(
                        &mut world.resource_mut::<Assets<Block>>(),
                        actor,
                        "Fixed actor",
                        size,
                    )
                });
            app.world_mut()
                .get_mut::<EditQueue>(root)
                .unwrap()
                .push(PlaceFixedActor { anchor, block });
        }
        app.world_mut()
            .get_mut::<EditQueue>(root)
            .unwrap()
            .push(RegionModify::single(blocker, grass.clone()));
        finish_edits(&mut app, root);
        let actor_at =
            |app: &App, pos: BlockPos| chunk_at(app, root, pos).get_fixed_actor(pos.local_pos());
        for (anchor, clicked) in [(one, one), (tall, BlockPos::new(3, 2, 1))] {
            let entity = actor_at(&app, anchor).unwrap();
            let uuid = *app.world().get::<ActorUuid>(entity).unwrap();
            let before = *app.world().get::<Transform>(entity).unwrap();
            inspect_turn(&mut app, system, root, clicked, RotationAxis::Y, 1);
            assert_eq!(actor_at(&app, clicked), Some(entity));
            assert_eq!(app.world().get::<ActorUuid>(entity), Some(&uuid));
            assert_eq!(
                app.world().get::<FixedActor>(entity).unwrap().rotation(),
                FixedActorRotation::Right
            );
            let after = app.world().get::<Transform>(entity).unwrap();
            assert_eq!(after.translation, before.translation);
            assert_eq!(after.rotation, FixedActorRotation::Right.quaternion());
        }

        let entity = actor_at(&app, wide).unwrap();
        let history = app.world().get::<EditQueue>(root).unwrap().history_state();
        inspect_turn(&mut app, system, root, original_edge, RotationAxis::Y, 1);
        assert_eq!(
            app.world().resource::<Editor>().status,
            "Not enough room to rotate"
        );
        assert_eq!(
            app.world().get::<EditQueue>(root).unwrap().history_state(),
            history
        );
        assert_eq!(actor_at(&app, original_edge), Some(entity));
        assert_eq!(block_at(&app, root, blocker), grass);

        inspect_turn(&mut app, system, root, original_edge, RotationAxis::Y, 2);
        assert_eq!(actor_at(&app, original_edge), Some(entity));
        assert_eq!(
            app.world().get::<FixedActor>(entity).unwrap().rotation(),
            FixedActorRotation::Half
        );

        app.world_mut()
            .get_mut::<EditQueue>(root)
            .unwrap()
            .push(RegionModify::single(blocker, air.clone()));
        finish_edits(&mut app, root);
        inspect_turn(&mut app, system, root, original_edge, RotationAxis::Y, 1);
        assert_eq!(actor_at(&app, wide), Some(entity));
        assert_eq!(actor_at(&app, blocker), Some(entity));
        assert_eq!(block_at(&app, root, original_edge), air);
        assert_eq!(
            app.world().get::<FixedActor>(entity).unwrap().size(),
            UVec3::new(1, 1, 2)
        );

        app.world_mut().get_mut::<EditQueue>(root).unwrap().undo();
        finish_edits(&mut app, root);
        assert_eq!(actor_at(&app, original_edge), Some(entity));
        assert_eq!(block_at(&app, root, blocker), air);
        assert_eq!(
            app.world().get::<FixedActor>(entity).unwrap().rotation(),
            FixedActorRotation::Half
        );
        app.world_mut().get_mut::<EditQueue>(root).unwrap().redo();
        finish_edits(&mut app, root);
        assert_eq!(actor_at(&app, blocker), Some(entity));
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn turning_turns_composite_parts_and_reports_an_unsupported_turn() {
        use bones_cubed::block::rotation::RotationAxis;
        use bones_cubed::edit::edit::AddToComposite;

        use crate::block_inspector::{Inspector, controls};
        use crate::tools::{Tool, Tools};

        let (mut app, dir, root) = tool_test_world();
        app.init_resource::<Inspector>();
        let registry = app.world().resource::<ContentRegistry>();
        let handles: Vec<_> = ["<block:terrain:dirt_slab>", "<block:terrain:dirt_stairs>"]
            .into_iter()
            .map(|id| {
                registry
                    .handle(&id.parse().unwrap())
                    .unwrap()
                    .clone()
                    .typed::<Block>()
            })
            .collect();
        let pos = BlockPos::new(1, 1, 1);
        let source = [(handles[0].clone(), 1), (handles[1].clone(), 2)];
        let mut queue = app.world_mut().get_mut::<EditQueue>(root).unwrap();
        for (block, state) in &source {
            queue.push(AddToComposite {
                pos,
                block: block.clone(),
                state: *state,
            });
        }
        finish_edits(&mut app, root);
        app.world_mut().resource_mut::<Tools>().tool = Tool::EditBlock;
        let system = app.world_mut().register_system(controls);
        inspect_turn(&mut app, system, root, pos, RotationAxis::Z, -1);
        let history = app.world().get::<EditQueue>(root).unwrap().history_state();
        let parts = |app: &App| {
            chunk_at(app, root, pos)
                .composition(block_state_at(app, root, pos).1)
                .unwrap()
                .to_vec()
        };
        let blocks = app.world().resource::<Assets<Block>>();
        let expected = source
            .iter()
            .map(|(block, state)| {
                (
                    block.clone(),
                    blocks
                        .get(block)
                        .unwrap()
                        .rotate_around_by(*state, RotationAxis::Z, -1),
                )
            })
            .collect::<Vec<_>>();
        assert_ne!(expected, source);
        assert_eq!(parts(&app), expected);
        inspect_turn(
            &mut app,
            system,
            root,
            BlockPos::default(),
            RotationAxis::Y,
            1,
        );
        assert_eq!(
            app.world().resource::<Editor>().status,
            "This block cannot turn around that axis"
        );
        assert_eq!(
            app.world().get::<EditQueue>(root).unwrap().history_state(),
            history
        );
        app.world_mut().get_mut::<EditQueue>(root).unwrap().undo();
        finish_edits(&mut app, root);
        assert_eq!(parts(&app), source);
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn edit_block_changes_composite_parts_and_undoes_each_action() {
        use bones_cubed::block::rotation::RotationAxis;
        use bones_cubed::block::shape::{ShapeProperties, Slab};
        use bones_cubed::edit::edit::AddToComposite;

        use crate::block_inspector::{Inspector, controls};
        use crate::tools::{Tool, Tools};

        let (mut app, dir, root) = tool_test_world();
        app.init_resource::<Inspector>();
        let slab = app
            .world()
            .resource::<ContentRegistry>()
            .handle(&"<block:terrain:dirt_slab>".parse().unwrap())
            .unwrap()
            .clone()
            .typed::<Block>();
        let grass = block_at(&app, root, BlockPos::default());
        let pos = BlockPos::new(1, 1, 1);
        let initial = ShapeProperties::Slab(Slab {
            height: 1,
            centered: false,
        })
        .apply(1);
        let mut queue = app.world_mut().get_mut::<EditQueue>(root).unwrap();
        queue.push(AddToComposite {
            pos,
            block: slab.clone(),
            state: initial,
        });
        queue.push(AddToComposite {
            pos,
            block: grass.clone(),
            state: 0,
        });
        finish_edits(&mut app, root);

        app.world_mut().resource_mut::<Tools>().tool = Tool::EditBlock;
        let system = app.world_mut().register_system(controls);
        inspect_click(&mut app, system, root, pos);
        let parts = |app: &App| {
            let index = block_state_at(app, root, pos).1;
            chunk_at(app, root, pos)
                .composition(index)
                .unwrap()
                .to_vec()
        };
        let changed = ShapeProperties::Slab(Slab {
            height: 4,
            centered: false,
        })
        .apply(1);
        // A new inspection edits the whole stack, which has no shape fields.
        inspect_action(&mut app, system, "inspect-slab-height", Value::from(5.0));
        finish_edits(&mut app, root);
        assert_eq!(parts(&app), [(slab.clone(), initial), (grass.clone(), 0)]);

        inspect_action(&mut app, system, "inspect-part", Value::from(0.0));
        inspect_action(&mut app, system, "inspect-slab-height", Value::from(5.0));
        finish_edits(&mut app, root);
        assert_eq!(parts(&app), [(slab.clone(), changed), (grass.clone(), 0)]);

        // The ring turns every part, and grass doesn't turn.
        inspect_turn(&mut app, system, root, pos, RotationAxis::Y, 1);
        let turned = app
            .world()
            .resource::<Assets<Block>>()
            .get(&slab)
            .unwrap()
            .rotate_around(changed, RotationAxis::Y);
        assert_ne!(turned, changed);
        assert_eq!(parts(&app), [(slab.clone(), turned), (grass, 0)]);

        inspect_action(&mut app, system, "inspect-remove", Value::from(1.0));
        finish_edits(&mut app, root);
        assert_eq!(block_state_at(&app, root, pos), (slab.clone(), turned));
        for _ in 0 .. 3 {
            app.world_mut().get_mut::<EditQueue>(root).unwrap().undo();
            finish_edits(&mut app, root);
        }
        assert_eq!(parts(&app)[0], (slab.clone(), initial));

        clipboard_key(&mut app, system, &[KeyCode::Escape]);
        inspect_action(&mut app, system, "inspect-slab-height", Value::from(8.0));
        finish_edits(&mut app, root);
        assert_eq!(parts(&app)[0], (slab, initial));
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn edit_block_turns_and_reorders_one_composite_part() {
        use bones_cubed::block::rotation::RotationAxis;
        use bones_cubed::block::shape::{ShapeProperties, Slab};
        use bones_cubed::edit::edit::AddToComposite;

        use crate::block_inspector::{Inspector, controls};
        use crate::tools::{Tool, Tools};
        use crate::transform_gizmo::{GizmoAction, GizmoKind, TransformGizmo};

        let (mut app, dir, root) = tool_test_world();
        app.init_resource::<Inspector>();
        let slab = app
            .world()
            .resource::<ContentRegistry>()
            .handle(&"<block:terrain:dirt_slab>".parse().unwrap())
            .unwrap()
            .clone()
            .typed::<Block>();
        let pos = BlockPos::new(1, 1, 1);
        let low = ShapeProperties::Slab(Slab {
            height: 4,
            centered: false,
        })
        .apply(0);
        let thin = ShapeProperties::Slab(Slab {
            height: 2,
            centered: false,
        })
        .apply(0);
        let mut queue = app.world_mut().get_mut::<EditQueue>(root).unwrap();
        for state in [low, thin] {
            queue.push(AddToComposite {
                pos,
                block: slab.clone(),
                state,
            });
        }
        finish_edits(&mut app, root);
        let parts = |app: &App| {
            let index = block_state_at(app, root, pos).1;
            chunk_at(app, root, pos)
                .composition(index)
                .unwrap()
                .to_vec()
        };
        assert_eq!(parts(&app), [(slab.clone(), low), (slab.clone(), thin)]);

        app.world_mut().resource_mut::<Tools>().tool = Tool::EditBlock;
        let system = app.world_mut().register_system(controls);
        inspect_click(&mut app, system, root, pos);
        let outline = |app: &App| app.world().resource::<TransformGizmo>().outline().len();
        // <ALL> outlines nothing; a selected part is outlined.
        assert_eq!(outline(&app), 0);
        inspect_action(&mut app, system, "inspect-part", Value::from(1.0));
        assert!(outline(&app) >= 12, "{}", outline(&app));
        let turn = |app: &mut App, axis| {
            let kind = GizmoKind::Block {
                turn: [true; 3],
                mirror: [true; 3],
            };
            app.world_mut()
                .resource_mut::<TransformGizmo>()
                .push_for_test(kind, GizmoAction::Turn(axis, 1));
            app.world_mut().run_system(system).unwrap();
            finish_edits(app, root);
        };
        // Only the selected part turns.
        turn(&mut app, RotationAxis::X);
        let blocks = app.world().resource::<Assets<Block>>();
        let turned = blocks
            .get(&slab)
            .unwrap()
            .rotate_around(thin, RotationAxis::X);
        assert_ne!(turned, thin);
        assert_eq!(parts(&app), [(slab.clone(), low), (slab.clone(), turned)]);

        // Moving it up draws it first, and it stays selected.
        inspect_action(&mut app, system, "inspect-up", Value::from(1.0));
        finish_edits(&mut app, root);
        assert_eq!(parts(&app), [(slab.clone(), turned), (slab.clone(), low)]);
        turn(&mut app, RotationAxis::X);
        let twice = app
            .world()
            .resource::<Assets<Block>>()
            .get(&slab)
            .unwrap()
            .rotate_around(turned, RotationAxis::X);
        assert_eq!(parts(&app), [(slab.clone(), twice), (slab.clone(), low)]);

        // The first part can't move up, and the last can't move down.
        let undo_len = app.world().get::<EditQueue>(root).unwrap().undo_len();
        inspect_action(&mut app, system, "inspect-up", Value::from(0.0));
        inspect_action(&mut app, system, "inspect-down", Value::from(1.0));
        finish_edits(&mut app, root);
        assert_eq!(
            app.world().get::<EditQueue>(root).unwrap().undo_len(),
            undo_len
        );

        inspect_action(&mut app, system, "inspect-down", Value::from(0.0));
        finish_edits(&mut app, root);
        assert_eq!(parts(&app), [(slab.clone(), low), (slab, twice)]);
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn paint_replaces_occupied_cells_and_keeps_compatible_orientation() {
        use bevy::ecs::system::RunSystemOnce;
        use bones_cubed::block::rotation::MIRRORED;
        use bones_cubed::block::shape::{ShapeProperties, Stairs};
        use bones_cubed::edit::edit::SetBlock;

        use crate::palette::{Palette, build_palette};
        use crate::tools::{ToolMode, Tools, use_tools};

        let (mut app, dir, root) = tool_test_world();
        app.world_mut().run_system_once(build_palette).unwrap();
        let palette = app.world().resource::<Palette>();
        let block = |label| {
            palette
                .entries
                .iter()
                .find(|entry| entry.label == label)
                .unwrap()
                .block
                .clone()
        };
        let stairs = block("Dirt Stairs");
        let slab = block("Dirt Slab");
        let grass = block("Grass");
        let a = BlockPos::new(1, 1, 1);
        let gap = BlockPos::new(2, 1, 1);
        let b = BlockPos::new(3, 1, 1);
        let air = block_at(&app, root, gap);
        let mut queue = app.world_mut().get_mut::<EditQueue>(root).unwrap();
        let properties = ShapeProperties::Stairs(Stairs {
            steps: 3,
            inner: true,
            outer: false,
        });
        for (pos, state) in [
            (a, properties.apply(7 | MIRRORED)),
            (b, properties.apply(2)),
        ] {
            queue.push(SetBlock {
                pos,
                block: stairs.clone(),
                state,
            });
        }
        finish_edits(&mut app, root);
        app.world_mut()
            .resource_mut::<Palette>()
            .select_block(&slab);
        let system = app.world_mut().register_system(use_tools);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyP);
        tool_frame(&mut app, system, root, a, Some(true));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset_all();
        assert_eq!(app.world().resource::<Tools>().mode, ToolMode::Paint);
        tool_frame(&mut app, system, root, b, Some(false));
        finish_edits(&mut app, root);
        assert_eq!(block_state_at(&app, root, a), (slab.clone(), 7 | MIRRORED));
        assert_eq!(block_state_at(&app, root, b), (slab, 2));
        assert_eq!(block_at(&app, root, gap), air);
        assert_eq!(block_at(&app, root, BlockPos::new(1, 2, 1)), air);

        app.world_mut()
            .resource_mut::<Palette>()
            .select_block(&grass);
        tool_frame(&mut app, system, root, a, Some(true));
        tool_frame(&mut app, system, root, a, Some(false));
        finish_edits(&mut app, root);
        assert_eq!(block_state_at(&app, root, a), (grass, 0));

        app.world_mut().get_mut::<EditQueue>(root).unwrap().undo();
        finish_edits(&mut app, root);
        assert_eq!(block_state_at(&app, root, a).1, 7 | MIRRORED);
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sphere_erases_its_cells_and_select_temporarily_uses_cuboid() {
        use bones_cubed::edit::edit::RegionModify;
        use bones_cubed::edit::filter::SingleBlock;
        use bones_cubed::edit::gizmos::ThickOutline;
        use bones_cubed::edit::shape::{BlockBox, Cuboid};

        use crate::clipboard::{Clipboard, use_clipboard};
        use crate::ghost::GhostTarget;
        use crate::preview_volume::PreviewVolume;
        use crate::tools::{Brush, ToolMode, Tools, use_tools};

        let (mut app, dir, root) = tool_test_world();
        let first = BlockPos::new(5, 1, 5);
        let last = BlockPos::new(9, 5, 9);
        let center = BlockPos::new(7, 3, 7);
        let bounds = BlockBox::from_corners(first, last);
        let air = block_at(&app, root, center);
        let grass = block_at(&app, root, BlockPos::default());
        app.world_mut()
            .get_mut::<EditQueue>(root)
            .unwrap()
            .push(RegionModify::new(
                Cuboid(bounds),
                SingleBlock(grass.clone()),
            ));
        finish_edits(&mut app, root);

        let system = app.world_mut().register_system(use_tools);
        let clipboard = app.world_mut().register_system(use_clipboard);
        app.world_mut().run_system(clipboard).unwrap();
        app.world_mut().resource_mut::<Tools>().brush = Brush::Sphere;
        let key = |app: &mut App, key| {
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(key)
        };
        let clear_keys = |app: &mut App| {
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .reset_all()
        };
        key(&mut app, KeyCode::KeyE);
        tool_frame(&mut app, system, root, first, Some(true));
        clear_keys(&mut app);
        let mut previews = app.world_mut().query::<(&PreviewVolume, &ThickOutline)>();
        assert!(matches!(
            previews.single(app.world()).unwrap().0,
            PreviewVolume::Erase
        ));
        assert!(
            app.world_mut()
                .query::<&GhostTarget>()
                .single(app.world())
                .is_err()
        );
        tool_frame(&mut app, system, root, last, Some(false));
        finish_edits(&mut app, root);
        assert_eq!(block_at(&app, root, center), air);
        assert_eq!(block_at(&app, root, BlockPos::new(5, 3, 7)), air);
        assert_eq!(block_at(&app, root, first), grass);
        assert_eq!(block_at(&app, root, last), grass);

        key(&mut app, KeyCode::KeyM);
        tool_frame(&mut app, system, root, first, Some(true));
        clear_keys(&mut app);
        tool_frame(&mut app, system, root, last, Some(false));
        assert_eq!(app.world().resource::<Clipboard>().selection, Some(bounds));
        assert_eq!(block_at(&app, root, first), grass);
        app.world_mut().run_system(clipboard).unwrap();
        // The live outline and the selected volume both use the thick group.
        assert_eq!(previews.iter(app.world()).count(), 2);
        assert!(
            previews
                .iter(app.world())
                .all(|(volume, _)| matches!(volume, PreviewVolume::Select))
        );

        key(&mut app, KeyCode::KeyB);
        tool_frame(&mut app, system, root, first, None);
        clear_keys(&mut app);
        let tools = app.world().resource::<Tools>();
        assert_eq!((tools.mode, tools.brush), (ToolMode::Place, Brush::Sphere));

        // Shift uses the same brush and latches Erase for the whole gesture.
        key(&mut app, KeyCode::ShiftLeft);
        tool_frame(&mut app, system, root, first, Some(true));
        clear_keys(&mut app);
        tool_frame(&mut app, system, root, first, Some(false));
        finish_edits(&mut app, root);
        assert_eq!(block_at(&app, root, first), air);
        assert_eq!(app.world().resource::<Tools>().mode, ToolMode::Place);
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_composite_tool_shows_the_block_it_adds_inside_the_hovered_cell() {
        use bevy::ecs::system::RunSystemOnce;

        use crate::ghost::{GhostModel, GhostTarget};
        use crate::palette::{Palette, build_palette};
        use crate::tools::{Tool, Tools, use_tools};

        let (mut app, dir, root) = tool_test_world();
        app.world_mut().run_system_once(build_palette).unwrap();
        let mut palette = app.world_mut().resource_mut::<Palette>();
        let index = palette
            .entries
            .iter()
            .position(|entry| entry.label == "Dirt Slab")
            .unwrap();
        palette.selected = Some(index);
        let slab = palette.entries[index].block.clone();
        app.world_mut().resource_mut::<Tools>().tool = Tool::Composite;
        let system = app.world_mut().register_system(use_tools);
        let cell = BlockPos::new(1, 0, 1);
        tool_frame(&mut app, system, root, cell, None);
        let ghost = app
            .world_mut()
            .query::<&GhostTarget>()
            .single(app.world())
            .unwrap();
        // Inside the hovered cell, not in front of it.
        assert_eq!((ghost.world, ghost.pos), (root, cell));
        assert!(matches!(&ghost.model, GhostModel::Inside(parts) if parts[0].0 == slab));
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_composite_tool_stacks_a_picked_composite_onto_the_cell() {
        use bevy::ecs::system::RunSystemOnce;
        use bones_cubed::block::shape::{ShapeProperties, Slab};

        use crate::bookmarks::Bookmark;
        use crate::ghost::{GhostModel, GhostTarget};
        use crate::palette::{Palette, build_palette};
        use crate::tools::{Tool, Tools, use_tools};

        let (mut app, dir, root) = tool_test_world();
        app.world_mut().run_system_once(build_palette).unwrap();
        let slab = app
            .world()
            .resource::<ContentRegistry>()
            .handle(&"<block:terrain:dirt_slab>".parse().unwrap())
            .unwrap()
            .clone()
            .typed::<Block>();
        let slab_state = |height| {
            ShapeProperties::Slab(Slab {
                height,
                centered: false,
            })
            .apply(0)
        };
        let picked = vec![(slab.clone(), slab_state(4)), (slab.clone(), slab_state(2))];
        app.world_mut()
            .resource_scope(|world, mut tools: Mut<Tools>| {
                world.resource_scope(|world, mut palette: Mut<Palette>| {
                    tools
                        .restore(
                            &Bookmark::Composite(picked.clone()),
                            &mut palette,
                            world.resource::<Assets<Block>>(),
                        )
                        .unwrap();
                });
            });
        app.world_mut().resource_mut::<Tools>().tool = Tool::Composite;
        let system = app.world_mut().register_system(use_tools);
        let cell = BlockPos::new(1, 0, 1);
        let grass = block_state_at(&app, root, cell);

        tool_frame(&mut app, system, root, cell, None);
        let ghost = app
            .world_mut()
            .query::<&GhostTarget>()
            .single(app.world())
            .unwrap();
        assert_eq!(ghost.model, GhostModel::Inside(picked.clone()));

        let undo_len = app.world().get::<EditQueue>(root).unwrap().undo_len();
        tool_frame(&mut app, system, root, cell, Some(true));
        tool_frame(&mut app, system, root, cell, Some(false));
        finish_edits(&mut app, root);
        let index = block_state_at(&app, root, cell).1;
        let mut expected = vec![grass.clone()];
        expected.extend(picked);
        assert_eq!(
            chunk_at(&app, root, cell).composition(index).unwrap(),
            expected.as_slice()
        );
        // One undo step takes the whole stack back off.
        assert_eq!(
            app.world().get::<EditQueue>(root).unwrap().undo_len(),
            undo_len + 1
        );
        app.world_mut().get_mut::<EditQueue>(root).unwrap().undo();
        finish_edits(&mut app, root);
        assert_eq!(block_state_at(&app, root, cell), grass);
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_status_bar_shows_the_size_while_dragging() {
        use crate::tools::{Tool, ToolMode, Tools, use_tools};

        let (mut app, dir, root) = tool_test_world();
        {
            let mut tools = app.world_mut().resource_mut::<Tools>();
            tools.tool = Tool::Brush;
            tools.mode = ToolMode::Select;
        }
        let system = app.world_mut().register_system(use_tools);
        tool_frame(&mut app, system, root, BlockPos::new(0, 0, 0), Some(true));
        tool_frame(&mut app, system, root, BlockPos::new(2, 0, 0), None);
        assert_eq!(app.world().resource::<Editor>().status, "3 x 1 x 1 blocks");
        tool_frame(&mut app, system, root, BlockPos::new(2, 0, 1), None);
        assert_eq!(app.world().resource::<Editor>().status, "3 x 1 x 2 blocks");
        tool_frame(&mut app, system, root, BlockPos::new(2, 0, 1), Some(false));
        assert_eq!(
            app.world().resource::<Editor>().status,
            "Selected 3 x 1 x 2 blocks"
        );
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_middle_click_picks_the_hovered_block_and_keeps_the_tool() {
        use bevy::ecs::system::RunSystemOnce;
        use bevy::window::PrimaryWindow;
        use bones_cubed::world::picking::HoveredBlock;
        use bones_cubed::world::pos::BlockFace;

        use crate::palette::{Palette, build_palette};
        use crate::tools::{Tool, ToolMode, Tools, use_tools};

        let (mut app, dir, root) = tool_test_world();
        app.world_mut().run_system_once(build_palette).unwrap();
        let window = app
            .world_mut()
            .spawn((Window::default(), PrimaryWindow))
            .id();
        let system = app.world_mut().register_system(use_tools);
        let grass = BlockPos::new(1, 0, 1);
        {
            let mut tools = app.world_mut().resource_mut::<Tools>();
            tools.tool = Tool::Brush;
            tools.mode = ToolMode::Erase;
        }
        let middle = |app: &mut App, from: Vec2, to: Vec2| {
            let ecs = app.world_mut();
            ecs.get_mut::<PickableWorld>(root).unwrap().hovered = Some(HoveredBlock {
                pos: grass,
                face: BlockFace::Top,
            });
            for (at, down) in [(from, true), (to, false)] {
                ecs.get_mut::<Window>(window)
                    .unwrap()
                    .set_cursor_position(Some(at));
                let mut mouse = ecs.resource_mut::<ButtonInput<MouseButton>>();
                if down {
                    mouse.press(MouseButton::Middle);
                } else {
                    mouse.release(MouseButton::Middle);
                }
                ecs.run_system(system).unwrap();
                ecs.resource_mut::<ButtonInput<MouseButton>>().clear();
            }
        };
        let selected = |app: &App| {
            app.world()
                .resource::<Palette>()
                .selected()
                .map(|entry| entry.label.clone())
        };
        app.world_mut().resource_mut::<Palette>().selected = None;

        // A drag orbits the camera and picks nothing.
        middle(&mut app, Vec2::new(100.0, 100.0), Vec2::new(140.0, 100.0));
        assert_eq!(selected(&app), None);

        middle(&mut app, Vec2::new(100.0, 100.0), Vec2::new(101.0, 100.0));
        assert_eq!(selected(&app).as_deref(), Some("Grass"));
        let tools = app.world().resource::<Tools>();
        assert_eq!((tools.tool, tools.mode), (Tool::Brush, ToolMode::Erase));
        assert_eq!(app.world().resource::<Editor>().status, "Picked Grass");
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn picking_rotated_blocks_preserves_state_until_a_manual_palette_selection() {
        use bevy::ecs::system::RunSystemOnce;
        use bones_cubed::block::rotation::MIRRORED;
        use bones_cubed::block::shape::{ShapeProperties, Stairs};
        use bones_cubed::edit::edit::{AddToComposite, SetBlock};

        use crate::ghost::{GhostModel, GhostTarget};
        use crate::palette::{Palette, build_palette};
        use crate::tools::{Tool, Tools, tool_events, use_tools};

        let (mut app, dir, root) = tool_test_world();
        app.world_mut().run_system_once(build_palette).unwrap();
        let palette = app.world().resource::<Palette>();
        let index = palette
            .entries
            .iter()
            .position(|entry| entry.label == "Dirt Stairs")
            .unwrap();
        let stairs = palette.entries[index].block.clone();
        let source = BlockPos::new(1, 1, 1);
        let properties = ShapeProperties::Stairs(Stairs {
            steps: 3,
            inner: true,
            outer: false,
        });
        let state = properties.apply(7 | MIRRORED);
        app.world_mut()
            .get_mut::<EditQueue>(root)
            .unwrap()
            .push(SetBlock {
                pos: source,
                block: stairs.clone(),
                state,
            });
        finish_edits(&mut app, root);

        let system = app.world_mut().register_system(use_tools);
        let click = |app: &mut App, pos| {
            tool_frame(app, system, root, pos, Some(true));
            tool_frame(app, system, root, pos, Some(false));
            finish_edits(app, root);
        };
        let floor = |x| BlockPos::new(x, 0, 1);
        let above = |x| BlockPos::new(x, 1, 1);
        app.world_mut().resource_mut::<Tools>().tool = Tool::Pick;
        click(&mut app, source);
        // Picking a shaped block places it with Place, keeping its shape.
        assert_eq!(app.world().resource::<Tools>().tool, Tool::Brush);
        tool_frame(&mut app, system, root, floor(2), None);
        let ghost = app
            .world_mut()
            .query::<&GhostTarget>()
            .single(app.world())
            .unwrap();
        assert_eq!((ghost.world, ghost.pos), (root, above(2)));
        assert_eq!(ghost.model, GhostModel::Block(stairs.clone(), state));
        click(&mut app, floor(2));
        assert_eq!(
            block_state_at(&app, root, above(2)),
            (stairs.clone(), state)
        );

        app.world_mut().resource_mut::<Tools>().tool = Tool::Brush;
        click(&mut app, floor(6));
        assert_eq!(
            block_state_at(&app, root, above(6)),
            (stairs.clone(), state)
        );

        emit_toolbar(
            &mut app,
            Value::dict([
                ("name", Value::from("palette")),
                ("value", Value::from(index as f64)),
            ]),
        );
        app.world_mut().run_system_once(tool_events).unwrap();
        click(&mut app, floor(3));
        assert_eq!(block_state_at(&app, root, above(3)), (stairs.clone(), 0));

        // The same stair can be picked as part of a composition. The clone
        // must store its own recipe in a different chunk when placed there.
        let second_state = properties.apply(2);
        app.world_mut()
            .get_mut::<EditQueue>(root)
            .unwrap()
            .push(AddToComposite {
                pos: source,
                block: stairs.clone(),
                state: second_state,
            });
        finish_edits(&mut app, root);
        app.world_mut().resource_mut::<Tools>().tool = Tool::Pick;
        click(&mut app, source);
        assert_eq!(app.world().resource::<Tools>().tool, Tool::Brush);
        click(&mut app, floor(-4));
        let (block, index) = block_state_at(&app, root, above(-4));
        assert_eq!(&block, app.world().resource::<BuiltinContent>().composite());
        assert_eq!(
            chunk_at(&app, root, above(-4)).composition(index).unwrap(),
            &[(stairs.clone(), state), (stairs, second_state)]
        );
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn escape_and_tool_changes_end_line_continuation() {
        use bevy::ecs::system::RunSystemOnce;
        use bones_cubed::world::builtin::BuiltinContent;

        use crate::palette::build_palette;
        use crate::tools::{Brush, Tool, ToolMode, Tools, use_tools};

        let (mut app, dir, root) = tool_test_world();
        app.world_mut().run_system_once(build_palette).unwrap();
        let system = app.world_mut().register_system(use_tools);
        let floor = |x, z| BlockPos::new(x, 0, z);
        let air = app.world().resource::<BuiltinContent>().air().clone();
        for (z, switch_to) in [
            (1, None),
            (3, Some(Tool::Pick)),
            (5, Some(Tool::Chunk)),
            (7, Some(Tool::Brush)),
        ] {
            {
                let mut tools = app.world_mut().resource_mut::<Tools>();
                tools.tool = Tool::Brush;
                tools.mode = ToolMode::Place;
                tools.brush = Brush::Line;
            }
            tool_frame(&mut app, system, root, floor(1, z), Some(true));
            tool_frame(&mut app, system, root, floor(3, z), Some(false));
            finish_edits(&mut app, root);
            assert_ne!(block_at(&app, root, BlockPos::new(3, 1, z)), air);
            if let Some(tool) = switch_to {
                let mut tools = app.world_mut().resource_mut::<Tools>();
                tools.tool = tool;
                if tool == Tool::Brush {
                    tools.mode = ToolMode::Erase;
                }
            } else {
                app.world_mut()
                    .resource_mut::<ButtonInput<KeyCode>>()
                    .press(KeyCode::Escape);
            }
            tool_frame(&mut app, system, root, floor(5, z), None);
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .reset_all();
            {
                let mut tools = app.world_mut().resource_mut::<Tools>();
                tools.tool = Tool::Brush;
                tools.mode = ToolMode::Place;
                tools.brush = Brush::Line;
            }
            tool_frame(&mut app, system, root, floor(5, z), Some(true));
            tool_frame(&mut app, system, root, floor(5, z), Some(false));
            finish_edits(&mut app, root);
            assert_eq!(block_at(&app, root, BlockPos::new(5, 1, z)), air);
        }
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn clipboard_key(app: &mut App, system: bevy::ecs::system::SystemId, keys: &[KeyCode]) {
        {
            let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            for key in keys {
                input.press(*key);
            }
        }
        app.world_mut().run_system(system).unwrap();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset_all();
    }

    fn clipboard_action(app: &mut App, system: bevy::ecs::system::SystemId, action: &str) {
        emit_toolbar(
            app,
            Value::dict([
                ("name", Value::from("paste-action")),
                ("value", Value::from(action)),
            ]),
        );
        app.world_mut().run_system(system).unwrap();
    }

    #[test]
    fn copy_carries_a_ghost_and_paste_requires_an_explicit_copy() {
        use bones_cubed::edit::shape::BlockBox;
        use bones_cubed::world::picking::HoveredBlock;
        use bones_cubed::world::pos::BlockFace;

        use crate::clipboard::{Clipboard, use_clipboard};
        use crate::ghost::GhostWorld;

        let (mut app, dir, root) = tool_test_world();
        let clipboard = app.world_mut().register_system(use_clipboard);
        app.world_mut().run_system(clipboard).unwrap();
        let aim = |app: &mut App, pos| {
            app.world_mut()
                .get_mut::<PickableWorld>(root)
                .unwrap()
                .hovered = Some(HoveredBlock {
                pos,
                face: BlockFace::Top,
            });
        };
        let ctrl_v = [KeyCode::ControlLeft, KeyCode::KeyV];
        let source = BlockPos::new(1, 0, 1);
        let grass = block_at(&app, root, source);
        app.world_mut().resource_mut::<Clipboard>().selection = Some(BlockBox::single(source));
        aim(&mut app, source);
        clipboard_key(&mut app, clipboard, &ctrl_v);
        assert!(!app.world().resource::<Clipboard>().is_pasting());
        assert_eq!(app.world().resource::<Editor>().status, "Nothing copied");

        // Loading a schematic opens placement independently of the copy slot.
        let schematic =
            bones_cubed::schematic::schematic::Schematic::new(UVec3::ONE, grass.clone());
        app.world_mut()
            .resource_mut::<Clipboard>()
            .paste_for_test(std::sync::Arc::new(schematic), source);
        clipboard_key(&mut app, clipboard, &[KeyCode::Escape]);
        clipboard_key(&mut app, clipboard, &ctrl_v);
        assert!(!app.world().resource::<Clipboard>().is_pasting());

        clipboard_key(&mut app, clipboard, &[KeyCode::ControlLeft, KeyCode::KeyC]);
        let preview = app.world().resource::<Clipboard>().preview().unwrap();
        assert!(app.world().get::<GhostWorld>(preview).is_some());
        assert_eq!(
            app.world().get::<Transform>(preview).unwrap().translation,
            Vec3::new(1.0, 1.0, 1.0)
        );
        app.add_systems(
            Update,
            crate::ghost::show_worlds
                .after(bones_cubed::world::WorldSystemSets::RemeshChunks)
                .before(bones_cubed::tileset::TilesetSystemSet::UpdateMaterialReference),
        );
        wait(&mut app, "translucent carry mesh", |ecs| {
            let mut query = ecs.query_filtered::<
                (&bones_cubed::tileset::material::UseTileset, &Mesh3d),
                With<crate::ghost::GhostSurface>,
            >();
            query.iter(ecs).any(|(tileset, mesh)| {
                let blended = ecs
                    .resource::<Assets<bones_cubed::tileset::Tileset>>()
                    .get(&tileset.0)
                    .is_some_and(|tileset| tileset.alpha_mode() == AlphaMode::Blend);
                let faded = ecs
                    .resource::<Assets<Mesh>>()
                    .get(&mesh.0)
                    .is_some_and(|mesh| {
                        matches!(
                            mesh.attribute(Mesh::ATTRIBUTE_COLOR),
                            Some(bevy::mesh::VertexAttributeValues::Float32x4(colors))
                                if colors.iter().all(|color| color[3] > 0.0 && color[3] < 1.0)
                        )
                    });
                blended && faded
            })
        });
        let target = BlockPos::new(4, 0, 1);
        aim(&mut app, target);
        app.world_mut().run_system(clipboard).unwrap();
        assert_eq!(
            app.world().get::<Transform>(preview).unwrap().translation,
            Vec3::new(4.0, 1.0, 1.0)
        );

        // Pinning uses the same ghost. A later hover leaves the position alone.
        clipboard_key(&mut app, clipboard, &ctrl_v);
        aim(&mut app, source);
        app.world_mut().run_system(clipboard).unwrap();
        assert_eq!(app.world().resource::<Clipboard>().preview(), Some(preview));
        assert_eq!(
            app.world().get::<Transform>(preview).unwrap().translation,
            Vec3::new(4.0, 1.0, 1.0)
        );
        clip_confirm(&mut app, clipboard, root);
        assert_eq!(block_at(&app, root, BlockPos::new(4, 1, 1)), grass);

        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn clip_confirm(app: &mut App, system: bevy::ecs::system::SystemId, world: Entity) {
        clipboard_key(app, system, &[KeyCode::Enter]);
        finish_edits(app, world);
        app.world_mut().run_system(system).unwrap();
    }

    #[test]
    fn selection_handles_move_and_turn_the_blocks_at_once() {
        use bones_cubed::block::rotation::RotationAxis;
        use bones_cubed::edit::edit::RegionModify;
        use bones_cubed::edit::shape::BlockBox;

        use crate::clipboard::{Clipboard, use_clipboard};
        use crate::transform_gizmo::{GizmoAction, GizmoKind, TransformGizmo};

        let (mut app, dir, root) = tool_test_world();
        let clipboard = app.world_mut().register_system(use_clipboard);
        app.world_mut().run_system(clipboard).unwrap();
        let pos = |x, z| BlockPos::new(x, 1, z);
        let air = block_at(&app, root, pos(2, 1));
        let grass = block_at(&app, root, BlockPos::new(1, 0, 1));
        let mut queue = app.world_mut().get_mut::<EditQueue>(root).unwrap();
        queue.push(RegionModify::single(pos(1, 1), grass.clone()));
        finish_edits(&mut app, root);
        let undo_before = app.world().get::<EditQueue>(root).unwrap().undo_len();
        let selection = BlockBox::from_corners(pos(1, 1), pos(2, 1));
        app.world_mut().resource_mut::<Clipboard>().selection = Some(selection);

        let handle = |app: &mut App, action| {
            app.world_mut()
                .resource_mut::<TransformGizmo>()
                .push_for_test(GizmoKind::Selection, action);
            app.world_mut().run_system(clipboard).unwrap();
            // Nothing is left to confirm.
            assert!(
                !app.world().resource::<Clipboard>().is_pasting() || {
                    finish_edits(app, root);
                    app.world_mut().run_system(clipboard).unwrap();
                    !app.world().resource::<Clipboard>().is_pasting()
                }
            );
        };

        // An arrow step moves the blocks, and the selection follows.
        handle(&mut app, GizmoAction::Move(IVec3::X));
        assert_eq!(block_at(&app, root, pos(1, 1)), air);
        assert_eq!(block_at(&app, root, pos(2, 1)), grass);
        let moved = BlockBox::from_corners(pos(2, 1), pos(3, 1));
        assert_eq!(app.world().resource::<Clipboard>().selection, Some(moved));

        // A negative quarter turn around Y takes east to north and stands the
        // row north to south, around its center.
        handle(&mut app, GizmoAction::Turn(RotationAxis::Y, -1));
        let selection = app.world().resource::<Clipboard>().selection.unwrap();
        assert_eq!(selection, BlockBox::from_corners(pos(2, 0), pos(2, 1)));
        assert_eq!(block_at(&app, root, pos(2, 0)), grass);
        assert_eq!(block_at(&app, root, pos(2, 1)), air);
        assert_eq!(
            app.world().get::<EditQueue>(root).unwrap().undo_len(),
            undo_before + 2
        );

        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn moves_clear_air_at_the_destination_and_undo_in_one_step_with_or_without_overlap() {
        use bones_cubed::edit::edit::RegionModify;
        use bones_cubed::edit::shape::BlockBox;

        use crate::clipboard::{Clipboard, use_clipboard};

        for offset in [1, 4] {
            let (mut app, dir, root) = tool_test_world();
            let clipboard = app.world_mut().register_system(use_clipboard);
            app.world_mut().run_system(clipboard).unwrap();
            let pos = |x| BlockPos::new(x, 1, 1);
            let air = block_at(&app, root, pos(2));
            let grass = block_at(&app, root, BlockPos::new(1, 0, 1));
            let dirt = app
                .world()
                .resource::<ContentRegistry>()
                .handle(&"<block:terrain:dirt>".parse().unwrap())
                .unwrap()
                .clone()
                .typed::<Block>();
            let mut queue = app.world_mut().get_mut::<EditQueue>(root).unwrap();
            for (x, block) in [
                (1, &grass),
                (3, &dirt),
                (4, &grass),
                (5, &dirt),
                (6, &grass),
                (7, &grass),
            ] {
                queue.push(RegionModify::single(pos(x), block.clone()));
            }
            finish_edits(&mut app, root);
            let before: Vec<_> = (1 ..= 7).map(|x| block_at(&app, root, pos(x))).collect();
            let undo_before = app.world().get::<EditQueue>(root).unwrap().undo_len();
            let selection = BlockBox::from_corners(pos(1), pos(3));
            app.world_mut().resource_mut::<Clipboard>().selection = Some(selection);
            clipboard_key(&mut app, clipboard, &[KeyCode::KeyG]);
            assert!(app.world().resource::<Clipboard>().is_pasting());
            for _ in 0 .. offset {
                clipboard_action(&mut app, clipboard, "x+");
            }
            assert_eq!(
                (1 ..= 7)
                    .map(|x| block_at(&app, root, pos(x)))
                    .collect::<Vec<_>>(),
                before
            );
            clip_confirm(&mut app, clipboard, root);
            let destination = BlockBox::from_corners(pos(1 + offset), pos(3 + offset));
            assert_eq!(
                app.world().resource::<Clipboard>().selection,
                Some(destination)
            );
            for x in 1 ..= 7 {
                let expected = if destination.contains(pos(x)) {
                    &before[(x - offset - 1) as usize]
                } else if selection.contains(pos(x)) {
                    &air
                } else {
                    &before[(x - 1) as usize]
                };
                assert_eq!(
                    &block_at(&app, root, pos(x)),
                    expected,
                    "offset {offset} at x={x}"
                );
            }

            let mut queue = app.world_mut().get_mut::<EditQueue>(root).unwrap();
            assert_eq!(queue.undo_len(), undo_before + 1);
            queue.undo();
            finish_edits(&mut app, root);
            assert_eq!(
                (1 ..= 7)
                    .map(|x| block_at(&app, root, pos(x)))
                    .collect::<Vec<_>>(),
                before
            );
            app.world_mut()
                .get_mut::<EditQueue>(root)
                .unwrap()
                .set_limit(Some(selection));
            app.world_mut().resource_mut::<Clipboard>().selection = Some(selection);
            clipboard_key(&mut app, clipboard, &[KeyCode::KeyG]);
            clipboard_action(&mut app, clipboard, "x+");
            clip_confirm(&mut app, clipboard, root);
            assert_eq!(
                app.world().resource::<Editor>().status,
                "Cannot move the selection outside the world bounds"
            );
            assert_eq!(
                app.world().resource::<Clipboard>().selection,
                Some(selection)
            );
            assert_eq!(
                (1 ..= 7)
                    .map(|x| block_at(&app, root, pos(x)))
                    .collect::<Vec<_>>(),
                before
            );

            clipboard_key(&mut app, clipboard, &[KeyCode::ControlLeft, KeyCode::KeyV]);
            assert!(
                !app.world().resource::<Clipboard>().is_pasting(),
                "moving does not populate the clipboard"
            );
            drop(app);
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn move_rotates_fixed_actors_and_cancel_leaves_the_source_in_place() {
        use bevy::ecs::system::RunSystemOnce;
        use bones_cubed::edit::edit::PlaceFixedActor;
        use bones_cubed::edit::shape::BlockBox;
        use bones_cubed::world::fixed_actor::{FixedActor, FixedActorRotation};
        use bones_cubed::world::picking::HoveredBlock;
        use bones_cubed::world::pos::BlockFace;

        use crate::clipboard::{Clipboard, use_clipboard};

        let (mut app, dir, root) = tool_test_world();
        let pack: Handle<Pack> = app
            .world()
            .resource::<AssetServer>()
            .load("packs://placement/placement.pack");
        app.world_mut()
            .resource_mut::<EditorAssets>()
            .packs
            .push(pack);
        wait(&mut app, "placement pack", |world| {
            world
                .resource::<ContentRegistry>()
                .contains_pack("placement")
        });
        app.world_mut()
            .run_system_once(crate::palette::build_palette)
            .unwrap();
        let types = app
            .world()
            .resource::<bones_cubed::world::fixed_actor::FixedActorTypes>();
        let registry = app.world().resource::<ContentRegistry>();
        let actor = registry
            .handle(&"<actor:placement:door>".parse().unwrap())
            .unwrap()
            .clone()
            .typed();
        let block = types.marker(&actor).unwrap().clone();
        let anchor = BlockPos::new(1, 1, 1);
        let mut queue = app.world_mut().get_mut::<EditQueue>(root).unwrap();
        queue.push(PlaceFixedActor { anchor, block }.with_rotation(FixedActorRotation::Left));
        finish_edits(&mut app, root);
        let initial = chunk_at(&app, root, anchor)
            .get_fixed_actor(anchor.local_pos())
            .unwrap();
        let history = app.world().get::<EditQueue>(root).unwrap().history_state();

        let clipboard = app.world_mut().register_system(use_clipboard);
        app.world_mut().run_system(clipboard).unwrap();
        app.world_mut().resource_mut::<Clipboard>().selection = Some(BlockBox::single(anchor));
        clipboard_key(&mut app, clipboard, &[KeyCode::KeyG]);
        assert!(
            !app.world().resource::<Clipboard>().is_pasting(),
            "partial actors cannot be lifted"
        );

        let selection = BlockBox::from_corners(anchor, BlockPos::new(2, 2, 1));
        app.world_mut().resource_mut::<Clipboard>().selection = Some(selection);
        for cancel in [
            &[KeyCode::Escape][..],
            &[KeyCode::ControlLeft, KeyCode::KeyZ][..],
        ] {
            clipboard_key(&mut app, clipboard, &[KeyCode::KeyG]);
            clipboard_action(&mut app, clipboard, "x+");
            clipboard_action(&mut app, clipboard, "rotate-left");
            clipboard_key(&mut app, clipboard, cancel);
            assert!(!app.world().resource::<Clipboard>().is_pasting());
            assert_eq!(
                app.world().resource::<Clipboard>().selection,
                Some(selection)
            );
            assert_eq!(
                app.world().get::<EditQueue>(root).unwrap().history_state(),
                history
            );
            assert!(app.world().get::<FixedActor>(initial).is_some());
        }

        clipboard_key(&mut app, clipboard, &[KeyCode::KeyG]);
        let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
        mouse.press(MouseButton::Left);
        app.world_mut()
            .get_mut::<PickableWorld>(root)
            .unwrap()
            .hovered = Some(HoveredBlock {
            pos: BlockPos::new(5, 0, 4),
            face: BlockFace::Top,
        });
        app.world_mut().run_system(clipboard).unwrap();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .reset_all();
        clipboard_action(&mut app, clipboard, "rotate-left");
        clip_confirm(&mut app, clipboard, root);

        let destination = BlockPos::new(5, 1, 3);
        let moved = chunk_at(&app, root, destination)
            .get_fixed_actor(destination.local_pos())
            .unwrap();
        assert_eq!(
            app.world().get::<FixedActor>(moved).unwrap().rotation(),
            FixedActorRotation::Half
        );
        assert_eq!(
            chunk_at(&app, root, anchor).get_fixed_actor(anchor.local_pos()),
            None
        );
        assert_eq!(
            app.world().resource::<Clipboard>().selection.unwrap().min(),
            destination
        );

        app.world_mut().get_mut::<EditQueue>(root).unwrap().undo();
        finish_edits(&mut app, root);
        assert_eq!(
            chunk_at(&app, root, destination).get_fixed_actor(destination.local_pos()),
            None
        );
        let restored = chunk_at(&app, root, anchor)
            .get_fixed_actor(anchor.local_pos())
            .unwrap();
        assert_eq!(
            app.world().get::<FixedActor>(restored).unwrap().rotation(),
            FixedActorRotation::Left
        );
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn paste_shortcuts_and_toolbar_history_do_not_conflict() {
        use std::sync::Arc;

        use bevy::ecs::system::RunSystemOnce;
        use bones_cubed::edit::edit::RegionModify;
        use bones_cubed::schematic::schematic::Schematic;

        use crate::clipboard::{Clipboard, use_clipboard};
        use crate::tools::use_tools;

        let (mut app, dir, root) = tool_test_world();
        let ecs = app.world_mut();
        let tools = ecs.register_system(use_tools);
        let clipboard = ecs.register_system(use_clipboard);
        let toolbar = ecs.spawn(NekoUITree::new(Handle::default())).id();
        let flags = |app: &mut App| {
            app.world_mut()
                .run_system_once(crate::update_toolbar)
                .unwrap();
            let tree = app.world().get::<NekoUITree>(toolbar).unwrap();
            ["can-undo", "can-redo"]
                .map(|name| tree.get_var(name).and_then(Value::as_bool).unwrap())
        };
        let floor = BlockPos::new(1, 0, 1);
        let grass = block_at(&app, root, floor);
        let both = |app: &mut App| {
            tool_frame(app, tools, root, floor, None);
            app.world_mut().run_system(clipboard).unwrap();
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .reset_all();
            finish_edits(app, root);
        };

        assert_eq!(flags(&mut app), [false, false]);
        let status = app.world().resource::<Editor>().status.clone();
        emit_toolbar(&mut app, Value::from("undo"));
        emit_toolbar(&mut app, Value::from("redo"));
        both(&mut app);
        assert_eq!(app.world().resource::<Editor>().status, status);
        let mut queue = app.world_mut().get_mut::<EditQueue>(root).unwrap();
        for x in [1, 2] {
            queue.push(RegionModify::single(BlockPos::new(x, 1, 1), grass.clone()));
        }
        finish_edits(&mut app, root);
        assert_eq!(flags(&mut app), [true, false]);
        emit_toolbar(&mut app, Value::from("undo"));
        both(&mut app);
        assert_eq!(flags(&mut app), [true, true]);

        let paste = Arc::new(Schematic::new(UVec3::ONE, grass.clone()));
        app.world_mut()
            .resource_mut::<Clipboard>()
            .paste_for_test(paste, BlockPos::new(4, 1, 1));
        both(&mut app);
        let preview = app.world().resource::<Clipboard>().preview().unwrap();
        for (key, shift) in [(KeyCode::KeyZ, true), (KeyCode::KeyY, false)] {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.press(KeyCode::ControlLeft);
            if shift {
                keys.press(KeyCode::ShiftLeft);
            }
            keys.press(key);
            both(&mut app);
            assert_eq!(flags(&mut app), [true, true]);
            assert!(app.world().resource::<Clipboard>().is_pasting());
        }
        emit_toolbar(&mut app, Value::from("undo"));
        both(&mut app);
        assert_eq!(flags(&mut app), [false, true]);
        assert!(app.world().resource::<Clipboard>().is_pasting());
        emit_toolbar(&mut app, Value::from("redo"));
        both(&mut app);
        assert_eq!(flags(&mut app), [true, true]);

        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::ControlLeft);
        keys.press(KeyCode::KeyZ);
        both(&mut app);
        assert!(!app.world().resource::<Clipboard>().is_pasting());
        assert!(app.world().get_entity(preview).is_err());
        assert_eq!(flags(&mut app), [true, true]);
        assert_eq!(block_at(&app, root, BlockPos::new(1, 1, 1)), grass);
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn flood_fills_stay_in_the_selection_and_stop_at_other_blocks() {
        use bones_cubed::edit::queue::EditEvent;
        use bones_cubed::edit::shape::BlockBox;

        use crate::actions::{FloodFill, flood_bounds};
        use crate::tools::FLOOD_RADIUS;

        let dir = temp_dir();
        let mut app = editor();
        select(
            &mut app,
            &dir.join("flood.sqlite"),
            Some(NewWorld {
                size: UVec3::new(3, 1, 2),
                floor_height: 2,
                floor: Some("<block:terrain:grass>".into()),
                lock_chunks: false,
            }),
        );
        wait(&mut app, "new world", settled);
        let root = open_world(&mut app);
        let block = |name: &str| {
            app.world()
                .resource::<ContentRegistry>()
                .handle(&name.parse().unwrap())
                .unwrap()
                .clone()
                .typed::<Block>()
        };
        let (grass, dirt) = (
            block("<block:terrain:grass>"),
            block("<block:terrain:dirt>"),
        );
        let fill = |app: &mut App, start: BlockPos, block: &Handle<Block>, selection| {
            let bounds = flood_bounds(start, selection, FLOOD_RADIUS);
            let world = app.world().get::<BWorld>(root).unwrap();
            let chunks = bounds
                .chunks()
                .filter(|chunk| world.get_chunk(*chunk).is_some())
                .collect();
            let mut queue = app.world_mut().get_mut::<EditQueue>(root).unwrap();
            let id = queue.push(FloodFill {
                start,
                block: block.clone(),
                bounds,
                chunks,
            });
            wait(app, "flood fill", |world| {
                world.get::<EditQueue>(root).unwrap().is_idle()
            });
            let mut queue = app.world_mut().get_mut::<EditQueue>(root).unwrap();
            match queue.poll() {
                Some(EditEvent::Applied(applied, summary)) if applied == id => summary.changed,
                event => panic!("unexpected {event:?}"),
            }
        };

        // Inside a selection, the fill stays in it.
        let selection = BlockBox::from_corners(BlockPos::new(-3, 0, -3), BlockPos::new(3, 1, 3));
        assert_eq!(
            fill(&mut app, BlockPos::new(0, 1, 0), &dirt, Some(selection)),
            98
        );
        assert_eq!(block_at(&app, root, BlockPos::new(3, 0, 3)), dirt);
        assert_eq!(block_at(&app, root, BlockPos::new(4, 0, 3)), grass);

        // Outside it, the fill goes around the dirt, through the whole floor
        // in reach, and not into the air above it.
        let floor = 48 * 32 * 2;
        let air = block_at(&app, root, BlockPos::new(0, 2, 0));
        assert_eq!(
            fill(&mut app, BlockPos::new(10, 0, 10), &air, None),
            floor - 98
        );
        assert_eq!(block_at(&app, root, BlockPos::new(-16, 1, -16)), air);
        assert_eq!(block_at(&app, root, BlockPos::new(0, 0, 0)), dirt);
        // Filling a block with itself changes nothing.
        assert_eq!(fill(&mut app, BlockPos::new(0, 0, 0), &dirt, None), 0);
    }

    #[test]
    fn chunk_tool_previews_and_edits_empty_chunks() {
        use bevy::light::NotShadowCaster;
        use bevy::picking::backend::ray::RayId;
        use bevy::picking::pointer::PointerId;
        use bones_cubed::edit::edit::RegionModify;

        use crate::chunk_tool::use_chunk_tool;
        use crate::tools::{Tool, Tools};

        let dir = temp_dir();
        let mut app = editor();
        init_tool_input(&mut app);
        select(
            &mut app,
            &dir.join("chunk-tool.sqlite"),
            Some(NewWorld {
                size: UVec3::ONE,
                floor_height: 0,
                floor: None,
                lock_chunks: false,
            }),
        );
        wait(&mut app, "new world", settled);
        let root = open_world(&mut app);
        let camera = app.world().resource::<Editor>().camera();
        let tool = app.world_mut().register_system(use_chunk_tool);
        app.world_mut().resource_mut::<Tools>().tool = Tool::Chunk;
        let ray = Ray3d::new(Vec3::new(8.0, 48.0, 8.0), Dir3::NEG_Y);
        app.world_mut()
            .resource_mut::<RayMap>()
            .map
            .insert(RayId::new(camera, PointerId::Mouse), ray);

        let preview = |app: &mut App| {
            let ecs = app.world_mut();
            let mut query = ecs.query_filtered::<
                (&Transform, &MeshMaterial3d<StandardMaterial>),
                With<NotShadowCaster>,
            >();
            let (transform, material) = query.single(ecs).unwrap();
            let color = ecs
                .resource::<Assets<StandardMaterial>>()
                .get(&material.0)
                .unwrap()
                .base_color
                .to_srgba();
            (transform.translation, color)
        };
        let click = |app: &mut App| {
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .press(MouseButton::Left);
            app.world_mut().run_system(tool).unwrap();
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .reset_all();
            app.update();
        };
        let adjacent = ChunkPos::new(0, 1, 0);
        let has_adjacent = |ecs: &World| {
            ecs.get::<BWorld>(root)
                .unwrap()
                .get_chunk(adjacent)
                .is_some()
        };

        click(&mut app);
        assert!(!has_adjacent(app.world()));
        assert_eq!(app.world().get::<EditQueue>(root).unwrap().undo_len(), 0);
        let (center, color) = preview(&mut app);
        assert_eq!(center, Vec3::new(8.0, 24.0, 8.0));
        assert!(color.red > 0.9 && color.green > 0.8 && color.blue < 0.2 && color.alpha < 0.5);
        assert!(
            app.world()
                .resource::<Editor>()
                .warning(app.world().resource::<Time>().elapsed())
                .contains("size limits")
        );

        app.world_mut()
            .get_mut::<SqliteWorld>(root)
            .unwrap()
            .set_bounds(None)
            .unwrap();
        click(&mut app);
        assert!(has_adjacent(app.world()));
        assert_eq!(
            preview(&mut app).1,
            Color::WHITE.with_alpha(0.27).to_srgba()
        );

        let pos = BlockPos::new(4, 16, 4);
        let air = block_at(&app, root, pos);
        let grass = app
            .world()
            .resource::<ContentRegistry>()
            .handle(&"<block:terrain:grass>".parse().unwrap())
            .unwrap()
            .clone()
            .typed::<Block>();
        app.world_mut()
            .get_mut::<EditQueue>(root)
            .unwrap()
            .push(RegionModify::single(pos, grass.clone()));
        app.update();
        assert_eq!(block_at(&app, root, pos), grass);

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ShiftRight);
        click(&mut app);
        assert!(!has_adjacent(app.world()));
        let (center, color) = preview(&mut app);
        assert_eq!(center, Vec3::new(8.0, 24.0, 8.0));
        assert!(color.red > 0.9 && color.green < 0.2 && color.blue < 0.2 && color.alpha < 0.5);

        let queue = |app: &mut App, undo| {
            let mut queue = app.world_mut().get_mut::<EditQueue>(root).unwrap();
            if undo {
                queue.undo();
            } else {
                queue.redo();
            }
            app.update();
        };
        queue(&mut app, true);
        assert_eq!(block_at(&app, root, pos), grass);
        queue(&mut app, true);
        assert_eq!(block_at(&app, root, pos), air);
        queue(&mut app, true);
        assert!(!has_adjacent(app.world()));
        queue(&mut app, false);
        assert_eq!(block_at(&app, root, pos), air);
        queue(&mut app, false);
        assert_eq!(block_at(&app, root, pos), grass);
        queue(&mut app, false);
        assert!(!has_adjacent(app.world()));

        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn new_worlds_use_the_dialog_settings_and_reopen() {
        let dir = temp_dir();
        let mut path = dir.join("new");
        add_world_extension(&mut path);
        assert_eq!(path, dir.join("new.b3world"));
        let mut app = editor();
        let grass = "<block:terrain:grass>";
        select(
            &mut app,
            &path,
            Some(NewWorld {
                size: UVec3::new(3, 1, 2),
                floor_height: 2,
                floor: Some(grass.into()),
                lock_chunks: true,
            }),
        );
        wait(&mut app, "new world", settled);
        let root = open_world(&mut app);
        let file = app.world().get::<SqliteWorld>(root).unwrap();
        assert!(file.chunks_locked());
        let bounds = file.bounds().unwrap();
        assert_eq!(
            (*bounds.min(), *bounds.max()),
            (IVec3::new(-1, 0, -1), IVec3::new(1, 0, 0))
        );
        assert_eq!(chunk_count(&app, root), 6);
        // The tools edit and pick the open world.
        assert_eq!(
            app.world().get::<EditQueue>(root).unwrap().history_limit(),
            16
        );
        assert!(app.world().get::<PickableWorld>(root).is_some());
        let chunk = app
            .world()
            .get::<BWorld>(root)
            .unwrap()
            .get_chunk(ChunkPos::new(0, 0, 0))
            .unwrap();
        assert!(app.world().get::<PickableChunk>(chunk).is_some());
        let registry = app.world().resource::<ContentRegistry>();
        let grass = registry
            .handle(&grass.parse().unwrap())
            .unwrap()
            .clone()
            .typed::<Block>();
        assert_eq!(block_at(&app, root, BlockPos::new(-16, 1, -16)), grass);
        assert_ne!(block_at(&app, root, BlockPos::new(-16, 2, -16)), grass);

        // Reopening closes the world, then loads every saved chunk. Its
        // manifest lists the terrain pack, so nothing needs confirming.
        select(&mut app, &path, None);
        wait(&mut app, "reopened world", settled);
        assert_eq!(app.world().resource::<Editor>().dialog, Dialog::None);
        let reopened = open_world(&mut app);
        assert_ne!(reopened, root);
        assert_eq!(chunk_count(&app, reopened), 6);
        assert_eq!(block_at(&app, reopened, BlockPos::new(16, 0, 0)), grass);

        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn flight_moves_the_camera_and_both_orbit_focus_points_at_the_same_speed() {
        use bevy_panorbit_camera::PanOrbitCamera;

        let (mut app, dir, _) = tool_test_world();
        let camera = app.world().resource::<Editor>().camera();
        let transform = *app.world().get::<Transform>(camera).unwrap();
        let forward = *transform.forward();
        assert!(forward.y.abs() > 0.1, "the framed camera looks down");
        let mut orbit = *app.world().get::<PanOrbitCamera>(camera).unwrap();
        // A mouse pan can still be interpolating when flight starts.
        orbit.target_focus = orbit.focus + Vec3::new(1.0, 0.0, 2.0);
        let system = app.world_mut().register_system(crate::fly_camera::fly);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);

        let travel = |app: &mut App, frames: usize, direction: Vec3| {
            app.world_mut()
                .entity_mut(camera)
                .insert((transform, orbit));
            for _ in 0 .. frames {
                app.world_mut()
                    .resource_mut::<Time>()
                    .advance_by(Duration::from_secs_f64(0.5 / frames as f64));
                app.world_mut().run_system(system).unwrap();
            }
            let moved = app.world().get::<Transform>(camera).unwrap();
            let focused = app.world().get::<PanOrbitCamera>(camera).unwrap();
            let delta = moved.translation - transform.translation;
            assert!(delta.length() > 0.0);
            assert!(delta.normalize().abs_diff_eq(direction, 0.0001));
            assert!(delta.abs_diff_eq(focused.focus - orbit.focus, 0.0002));
            assert!(delta.abs_diff_eq(focused.target_focus - orbit.target_focus, 0.0002));
            assert_eq!(moved.rotation, transform.rotation);
            delta
        };
        let slow_frames = travel(&mut app, 15, forward);
        let fast_frames = travel(&mut app, 60, forward);
        assert!(slow_frames.abs_diff_eq(fast_frames, 0.0002));

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::AltLeft);
        assert!(travel(&mut app, 15, forward).abs_diff_eq(slow_frames * 3.0, 0.0002));
        for (key, direction) in [
            (KeyCode::KeyS, -forward),
            (KeyCode::KeyA, -*transform.right()),
            (KeyCode::KeyD, *transform.right()),
            (KeyCode::Space, Vec3::Y),
            (KeyCode::KeyQ, Vec3::NEG_Y),
        ] {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.reset_all();
            keys.press(key);
            let delta = travel(&mut app, 1, direction);
            assert!((delta.length() - slow_frames.length()).abs() < 0.0002);
        }
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn flight_is_ignored_while_typing_using_shortcuts_or_outside_a_document() {
        use bevy_panorbit_camera::PanOrbitCamera;
        use neko_maid::NekoFocus;

        let (mut app, dir, _) = tool_test_world();
        let camera = app.world().resource::<Editor>().camera();
        let original = *app.world().get::<Transform>(camera).unwrap();
        let orbit = *app.world().get::<PanOrbitCamera>(camera).unwrap();
        let system = app.world_mut().register_system(crate::fly_camera::fly);
        let run = |app: &mut App| {
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(Duration::from_millis(40));
            app.world_mut().run_system(system).unwrap();
            assert_eq!(*app.world().get::<Transform>(camera).unwrap(), original);
            assert_eq!(*app.world().get::<PanOrbitCamera>(camera).unwrap(), orbit);
        };

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);
        let field = app.world_mut().spawn_empty().id();
        app.world_mut().resource_mut::<NekoFocus>().entity = Some(field);
        run(&mut app);

        app.world_mut().resource_mut::<NekoFocus>().entity = None;
        app.world_mut().resource_mut::<Editor>().dialog = Dialog::Recent;
        run(&mut app);

        app.world_mut().resource_mut::<Editor>().dialog = Dialog::None;
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.release(KeyCode::KeyW);
        keys.press(KeyCode::ControlLeft);
        keys.press(KeyCode::KeyS);
        run(&mut app);

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .release(KeyCode::ControlLeft);
        app.world_mut().resource_mut::<Editor>().active_world = None;
        run(&mut app);
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn opening_a_world_frames_the_chunks_with_blocks() {
        use bevy_panorbit_camera::PanOrbitCamera;

        let dir = temp_dir();
        let mut app = editor();
        // Two chunks high, with a floor in the lower one only.
        select(
            &mut app,
            &dir.join("tall.sqlite"),
            Some(NewWorld {
                size: UVec3::new(1, 2, 1),
                floor_height: 1,
                floor: Some("<block:terrain:grass>".into()),
                lock_chunks: false,
            }),
        );
        wait(&mut app, "new world", settled);
        open_world(&mut app);
        let camera = app.world().resource::<Editor>().camera();
        let focus = app.world().get::<PanOrbitCamera>(camera).unwrap().focus;
        assert_eq!(focus, Vec3::splat(8.0));

        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn world_settings_stats_and_recent_files_come_from_the_toolbar() {
        use bones_cubed::sqlite::keys;

        use crate::world_panels::{SizeMode, WorldPanels, panel_events};

        let dir = temp_dir();
        let path = dir.join("panels.sqlite");
        let mut app = editor();
        app.add_message::<NekoEvent>()
            .init_resource::<WorldPanels>()
            .add_systems(Update, (choose_world, panel_events).before(update_document));
        select(
            &mut app,
            &path,
            Some(NewWorld {
                size: UVec3::new(3, 1, 2),
                floor_height: 2,
                floor: Some("<block:terrain:grass>".into()),
                lock_chunks: false,
            }),
        );
        wait(&mut app, "new world", settled);
        let root = open_world(&mut app);
        fn file(app: &App, root: Entity) -> &SqliteWorld {
            app.world().get::<SqliteWorld>(root).unwrap()
        }
        let named =
            |name: &str, value: Value| Value::dict([("name", Value::from(name)), ("value", value)]);
        let dialog = |app: &App| app.world().resource::<Editor>().dialog.clone();

        // The settings panel starts with the world's settings.
        emit_toolbar(&mut app, Value::from("settings"));
        app.update();
        assert_eq!(dialog(&app), Dialog::Settings);
        let panels = app.world().resource::<WorldPanels>();
        assert!(!panels.lock_chunks);
        // A new world's size is written as two corners.
        assert_eq!(panels.size.mode, SizeMode::Region);
        assert_eq!(panels.size.from, ["-1", "0", "-1"].map(String::from));
        assert_eq!(panels.size.to, ["1", "0", "0"].map(String::from));

        // A corner that is not a whole number keeps the panel open and
        // changes nothing.
        emit_toolbar(&mut app, named("settings-lock", Value::from(true)));
        emit_toolbar(&mut app, named("size-to-y", Value::from("1.5")));
        emit_toolbar(&mut app, Value::from("apply-settings"));
        app.update();
        assert_eq!(dialog(&app), Dialog::Settings);
        assert!(!file(&app, root).chunks_locked());

        emit_toolbar(&mut app, named("size-mode", Value::from("radius")));
        emit_toolbar(&mut app, named("size-radius", Value::from(2.0)));
        emit_toolbar(&mut app, Value::from("apply-settings"));
        app.update();
        assert_eq!(dialog(&app), Dialog::None);
        assert!(file(&app, root).chunks_locked());
        let bounds = file(&app, root).bounds().unwrap();
        assert_eq!(
            (*bounds.min(), *bounds.max()),
            (IVec3::splat(-2), IVec3::splat(2))
        );
        assert!(file(&app, root).has_unsaved_changes());

        // Stats count the loaded chunks and the floor's blocks.
        emit_toolbar(&mut app, Value::from("stats"));
        app.update();
        assert_eq!(dialog(&app), Dialog::Stats);
        let stats = app.world().resource::<WorldPanels>().stats.clone().unwrap();
        assert_eq!(stats.loaded_chunks, 6);
        assert_eq!(stats.blocks, vec![("Grass".to_owned(), 6 * 16 * 16 * 2)]);
        assert!(stats.packs.is_some() && stats.saved_chunks.is_some());
        emit_toolbar(&mut app, Value::from("close-panel"));
        app.update();
        assert_eq!(dialog(&app), Dialog::None);

        // The world is the newest recent file, and opening it from the list
        // closes it first, saving the settings.
        let recent = app.world().resource::<Editor>().recent.existing();
        assert_eq!(recent, vec![std::path::absolute(&path).unwrap()]);
        emit_toolbar(&mut app, Value::from("recent"));
        app.update();
        assert_eq!(dialog(&app), Dialog::Recent);
        emit_toolbar(
            &mut app,
            named(
                "open-recent",
                Value::from(recent[0].to_string_lossy().into_owned()),
            ),
        );
        app.update();
        // Without auto-save, the unsaved settings ask first.
        wait(&mut app, "unsaved dialog", |world| {
            world.resource::<Editor>().dialog == Dialog::Unsaved
        });
        answer(&mut app, Answer::Save);
        wait(&mut app, "reopened world", |world| {
            settled(world)
                && world
                    .resource::<Editor>()
                    .active_world
                    .is_some_and(|w| w != root)
        });
        let reopened = open_world(&mut app);
        let file = app.world().get::<SqliteWorld>(reopened).unwrap();
        assert!(file.chunks_locked());
        assert_eq!(file.setting(keys::MAX_WORLD_SIZE), Some("2"));

        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn layer_slice_rebuilds_only_cut_chunks_and_routes_edits_to_the_document() {
        use bevy::ecs::system::RunSystemOnce;
        use bones_cubed::edit::edit::RegionModify;
        use bones_cubed::world::builtin::BuiltinContent;
        use bones_cubed::world::picking::HoveredBlock;
        use bones_cubed::world::pos::BlockFace;
        use bones_cubed::world::remesh::RenderedChunk;

        let dir = temp_dir();
        let mut app = slice_editor();
        select(
            &mut app,
            &dir.join("slice.sqlite"),
            Some(NewWorld {
                size: UVec3::new(1, 3, 1),
                floor_height: 48,
                floor: Some("<block:terrain:grass>".into()),
                lock_chunks: false,
            }),
        );
        wait(&mut app, "new world", settled);
        let root = open_world(&mut app);
        let overlay = |app: &mut App| {
            app.world_mut()
                .query_filtered::<Entity, With<SliceOf>>()
                .single(app.world())
                .unwrap()
        };
        let chunk = |app: &App, world, y| {
            app.world()
                .get::<BWorld>(world)
                .unwrap()
                .get_chunk(ChunkPos::new(0, y, 0))
        };
        let faces = |app: &App, chunk| {
            let world = app.world();
            let meshes = world.resource::<Assets<Mesh>>();
            world
                .get::<RenderedChunk>(chunk)
                .unwrap()
                .get_child_sub_meshes()
                .values()
                .map(|&mesh| {
                    let mesh = world.get::<Mesh3d>(mesh).unwrap();
                    meshes.get(&mesh.0).unwrap().indices().unwrap().len() / 6
                })
                .sum::<usize>()
        };

        emit_toolbar(&mut app, Value::from("toggle-layer-slice"));
        slice_height(&mut app, 1000);
        assert_eq!(app.world().resource::<LayerSlice>().height, 47);
        slice_height(&mut app, -1000);
        assert_eq!(app.world().resource::<LayerSlice>().height, 0);
        let tree = app
            .world_mut()
            .spawn(NekoUITree::new(Handle::default()))
            .id();
        for (key, height) in [
            (KeyCode::ArrowUp, 1),
            (KeyCode::ArrowDown, 0),
            (KeyCode::ArrowDown, 0),
        ] {
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(key);
            app.update();
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .reset_all();
            app.world_mut()
                .run_system_once(crate::update_toolbar)
                .unwrap();
            assert_eq!(app.world().resource::<LayerSlice>().height, height);
            let tree = app.world().get::<NekoUITree>(tree).unwrap();
            assert_eq!(
                tree.get_var("slice-height").and_then(Value::as_f64),
                Some(f64::from(height))
            );
        }
        slice_height(&mut app, 18);
        let preview = overlay(&mut app);
        let copy = chunk(&app, preview, 1).unwrap();
        let pos = BlockPos::new(0, 18, 0);
        let hidden_pos = BlockPos::new(0, 19, 0);
        let air = app.world().resource::<BuiltinContent>().air().clone();
        let grass = block_at(&app, root, pos);
        assert_ne!(grass, air);
        assert_eq!(block_at(&app, preview, pos), grass);
        assert_eq!(block_at(&app, preview, hidden_pos), air);
        assert_eq!(block_at(&app, root, hidden_pos), grass);
        assert!(chunk(&app, preview, 0).is_none());
        assert!(chunk(&app, preview, 2).is_none());
        assert_eq!(faces(&app, copy), 16 * 16 + 4 * 16 * 3);
        for y in [1, 2] {
            assert_eq!(
                app.world().get::<Visibility>(chunk(&app, root, y).unwrap()),
                Some(&Visibility::Hidden)
            );
        }
        app.update();
        assert_eq!(chunk(&app, preview, 1), Some(copy));

        // A hit in the preview addresses the same cell in the document's queue.
        let hit = HoveredBlock {
            pos,
            face: BlockFace::Top,
        };
        app.world_mut()
            .get_mut::<PickableWorld>(preview)
            .unwrap()
            .hovered = Some(hit);
        app.world_mut()
            .run_system_once(layer_slice::forward_hover)
            .unwrap();
        let target = app
            .world()
            .get::<PickableWorld>(root)
            .unwrap()
            .hovered
            .unwrap();
        assert_eq!(target, hit);
        assert!(app.world().get::<EditQueue>(preview).is_none());
        let mut queue = app.world_mut().get_mut::<EditQueue>(root).unwrap();
        queue.push(RegionModify::single(target.pos, air.clone()));
        app.update();
        assert_eq!(block_at(&app, root, pos), air);
        assert_eq!(block_at(&app, preview, pos), air);
        app.world_mut().get_mut::<EditQueue>(root).unwrap().undo();
        app.update();
        assert_eq!(block_at(&app, preview, pos), grass);

        slice_height(&mut app, 15);
        let empty = overlay(&mut app);
        assert!(app.world().get::<Children>(empty).is_none());
        let lower = chunk(&app, root, 0).unwrap();
        assert_eq!(faces(&app, lower), 6 * 16 * 16);

        emit_toolbar(&mut app, Value::from("toggle-layer-slice"));
        app.update();
        assert!(app.world().get_entity(empty).is_err());
        assert_eq!(faces(&app, lower), 5 * 16 * 16);
        assert_eq!(block_at(&app, root, hidden_pos), grass);
        for y in [0, 1, 2] {
            assert_eq!(
                app.world().get::<Visibility>(chunk(&app, root, y).unwrap()),
                Some(&Visibility::Inherited)
            );
        }
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn layer_slice_lets_the_place_tool_reach_inside_an_enclosed_cube() {
        use bevy::camera::visibility::{NoCpuCulling, VisibilityPlugin};
        use bevy::ecs::system::RunSystemOnce;
        use bevy::picking::backend::ray::RayId;
        use bevy::picking::pointer::PointerId;
        use bevy::transform::TransformPlugin;
        use bones_cubed::edit::edit::RegionModify;
        use bones_cubed::edit::filter::SingleBlock;
        use bones_cubed::edit::shape::{BlockBox, Cuboid, Hollow};
        use bones_cubed::world::builtin::BuiltinContent;
        use bones_cubed::world::picking::B3Camera;
        use bones_cubed::world::pos::BlockFace;

        use crate::palette::{Palette, build_palette};
        use crate::tools::use_tools;

        let dir = temp_dir();
        let mut app = slice_editor();
        init_tool_input(&mut app);
        app.add_plugins((TransformPlugin, VisibilityPlugin))
            .add_observer(|mesh: On<Add<Mesh3d>>, mut commands: Commands| {
                // Let inherited visibility determine which meshes the headless
                // ray can see.
                commands.entity(mesh.entity).insert(NoCpuCulling);
            });
        select(
            &mut app,
            &dir.join("hollow.sqlite"),
            Some(NewWorld {
                size: UVec3::ONE,
                floor_height: 1,
                floor: Some("<block:terrain:grass>".into()),
                ..default()
            }),
        );
        wait(&mut app, "new world", settled);
        let root = open_world(&mut app);
        app.world_mut().run_system_once(build_palette).unwrap();
        let selected = app
            .world()
            .resource::<Palette>()
            .selected()
            .unwrap()
            .block
            .clone();
        let grass = block_at(&app, root, BlockPos::default());
        let cube = BlockBox::from_corners(BlockPos::new(1, 1, 1), BlockPos::new(5, 5, 5));
        app.world_mut()
            .get_mut::<EditQueue>(root)
            .unwrap()
            .push(RegionModify::new(
                Hollow {
                    shape: Cuboid(cube),
                    thickness: 1,
                },
                SingleBlock(grass.clone()),
            ));
        app.update();
        let inside = BlockPos::new(3, 2, 3);
        let air = app.world().resource::<BuiltinContent>().air().clone();
        assert_eq!(block_at(&app, root, inside), air);

        let camera = app.world_mut().spawn((Camera::default(), B3Camera)).id();
        app.world_mut().resource_mut::<RayMap>().map.insert(
            RayId::new(camera, PointerId::Mouse),
            Ray3d::new(Vec3::new(3.5, 10.0, 3.5), Dir3::NEG_Y),
        );
        app.update();
        let hit = |app: &App| {
            app.world()
                .get::<PickableWorld>(root)
                .unwrap()
                .hovered
                .unwrap()
        };
        assert_eq!(
            hit(&app).pos,
            BlockPos::new(3, 5, 3),
            "the roof initially blocks the ray"
        );

        emit_toolbar(&mut app, Value::from("toggle-layer-slice"));
        slice_height(&mut app, 2);
        app.update();
        assert_eq!(hit(&app).pos, BlockPos::new(3, 1, 3));
        assert_eq!(hit(&app).face, BlockFace::Top);

        let tools = app.world_mut().register_system(use_tools);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.world_mut().run_system(tools).unwrap();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        app.world_mut().run_system(tools).unwrap();
        app.update();
        assert_eq!(block_at(&app, root, inside), selected);
        assert_eq!(block_at(&app, root, BlockPos::new(3, 5, 3)), grass);
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn layer_slice_hides_a_fixed_door_only_when_its_entire_footprint_is_above_it() {
        use bevy::camera::visibility::VisibilityPlugin;
        use bevy::ecs::system::RunSystemOnce;
        use bevy::transform::TransformPlugin;
        use bones_cubed::edit::edit::PlaceFixedActor;
        use bones_cubed::world::fixed_actor::{FixedActor, FixedActorRotation};

        use crate::ghost::{GhostModel, GhostTarget};
        use crate::palette::{Palette, build_palette};
        use crate::tools::{Tool, Tools, use_tools};

        let dir = temp_dir();
        let mut app = slice_editor();
        app.add_plugins((TransformPlugin, VisibilityPlugin));
        init_tool_input(&mut app);
        let pack: Handle<Pack> = app
            .world()
            .resource::<AssetServer>()
            .load("packs://placement/placement.pack");
        app.world_mut()
            .resource_mut::<EditorAssets>()
            .packs
            .push(pack);
        wait(&mut app, "placement pack", |world| {
            world
                .resource::<ContentRegistry>()
                .contains_pack("placement")
        });
        select(
            &mut app,
            &dir.join("door.sqlite"),
            Some(NewWorld {
                size: UVec3::ONE,
                ..default()
            }),
        );
        wait(&mut app, "new world", settled);
        let root = open_world(&mut app);
        app.world_mut().run_system_once(build_palette).unwrap();
        let block = app
            .world()
            .resource::<Palette>()
            .entries
            .iter()
            .find(|entry| entry.pack == "placement" && entry.label == "Door" && entry.fixed)
            .unwrap()
            .block
            .clone();

        let anchor = BlockPos::new(1, 1, 1);
        app.world_mut()
            .get_mut::<EditQueue>(root)
            .unwrap()
            .push(PlaceFixedActor { anchor, block }.with_rotation(FixedActorRotation::Left));
        app.update();
        let chunk = app
            .world()
            .get::<BWorld>(root)
            .unwrap()
            .get_chunk(anchor.chunk_pos())
            .unwrap();
        let actor = app
            .world()
            .get::<BChunk>(chunk)
            .unwrap()
            .get_fixed_actor(anchor.local_pos())
            .unwrap();
        assert_eq!(app.world().get::<FixedActor>(actor).unwrap().size().y, 2);
        emit_toolbar(&mut app, Value::from("toggle-layer-slice"));
        for (height, visible) in [(2, true), (1, true), (0, false)] {
            slice_height(&mut app, height);
            assert_eq!(
                app.world().get::<InheritedVisibility>(actor).unwrap().get(),
                visible,
                "door at slice Y={height}"
            );
        }

        // Pick from the second cell of the door's footprint, then place a copy.
        emit_toolbar(&mut app, Value::from("toggle-layer-slice"));
        app.update();
        let system = app.world_mut().register_system(use_tools);
        app.world_mut().resource_mut::<Tools>().tool = Tool::Pick;
        tool_frame(&mut app, system, root, BlockPos::new(1, 2, 1), Some(true));
        tool_frame(&mut app, system, root, BlockPos::new(1, 2, 1), Some(false));
        assert_eq!(app.world().resource::<Tools>().tool, Tool::Brush);
        let floor = BlockPos::new(5, 0, 1);
        tool_frame(&mut app, system, root, floor, None);
        let ghost = app
            .world_mut()
            .query::<&GhostTarget>()
            .single(app.world())
            .unwrap();
        assert_eq!(ghost.pos, BlockPos::new(5, 1, 1));
        assert!(matches!(
            ghost.model,
            GhostModel::Actor(_, FixedActorRotation::Left)
        ));
        tool_frame(&mut app, system, root, floor, Some(true));
        tool_frame(&mut app, system, root, floor, Some(false));
        finish_edits(&mut app, root);
        let copy_anchor = BlockPos::new(5, 1, 1);
        let copy = chunk_at(&app, root, copy_anchor)
            .get_fixed_actor(copy_anchor.local_pos())
            .unwrap();
        assert_eq!(
            app.world().get::<FixedActor>(copy).unwrap().rotation(),
            FixedActorRotation::Left
        );
        let mut palette = app.world_mut().resource_mut::<Palette>();
        let index = palette
            .entries
            .iter()
            .position(|entry| !entry.fixed)
            .unwrap();
        palette.select(index);
        app.world_mut().resource_mut::<Tools>().mode = crate::tools::ToolMode::Paint;
        tool_frame(&mut app, system, root, copy_anchor, Some(true));
        tool_frame(&mut app, system, root, BlockPos::new(5, 2, 1), Some(false));
        finish_edits(&mut app, root);
        for pos in [copy_anchor, BlockPos::new(5, 2, 1)] {
            assert_eq!(
                chunk_at(&app, root, pos).get_fixed_actor(pos.local_pos()),
                Some(copy)
            );
        }
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn layer_slice_marks_block_and_fill_edits_above_max_y_invalid() {
        use bevy::ecs::system::RunSystemOnce;
        use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
        use bones_cubed::edit::edit::RegionModify;
        use bones_cubed::edit::gizmos::ShapePreview;
        use bones_cubed::edit::shape::BlockBox;
        use bones_cubed::world::builtin::BuiltinContent;
        use bones_cubed::world::picking::HoveredBlock;
        use bones_cubed::world::pos::BlockFace;

        use crate::palette::{Palette, build_palette};
        use crate::tools::{INVALID_COLOR, Tool, Tools, use_tools};

        let dir = temp_dir();
        let mut app = slice_editor();
        init_tool_input(&mut app);
        select(
            &mut app,
            &dir.join("invalid.sqlite"),
            Some(NewWorld {
                size: UVec3::ONE,
                floor_height: 2,
                floor: Some("<block:terrain:grass>".into()),
                ..default()
            }),
        );
        wait(&mut app, "new world", settled);
        let root = open_world(&mut app);
        app.world_mut().run_system_once(build_palette).unwrap();
        let placed = app
            .world()
            .resource::<Palette>()
            .selected()
            .unwrap()
            .block
            .clone();
        let air = app.world().resource::<BuiltinContent>().air().clone();
        emit_toolbar(&mut app, Value::from("toggle-layer-slice"));
        slice_height(&mut app, 2);

        let tools = app.world_mut().register_system(use_tools);
        let aim = |app: &mut App, pos, face| {
            app.world_mut()
                .get_mut::<PickableWorld>(root)
                .unwrap()
                .hovered = Some(HoveredBlock { pos, face });
            app.world_mut().run_system(tools).unwrap();
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .clear_just_pressed(MouseButton::Left);
        };
        let outline = |app: &mut App| {
            let outline = app
                .world_mut()
                .query::<&ShapePreview>()
                .single(app.world())
                .unwrap();
            (outline.shape.bounds(), outline.color)
        };
        let press = |app: &mut App| {
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .press(MouseButton::Left)
        };
        let release = |app: &mut App| {
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .release(MouseButton::Left)
        };

        press(&mut app);
        aim(&mut app, BlockPos::new(1, 1, 1), BlockFace::Top);
        assert_ne!(outline(&mut app).1, INVALID_COLOR);
        release(&mut app);
        aim(&mut app, BlockPos::new(1, 1, 1), BlockFace::Top);
        app.update();
        assert_eq!(block_at(&app, root, BlockPos::new(1, 2, 1)), placed);

        press(&mut app);
        aim(&mut app, BlockPos::new(1, 2, 1), BlockFace::Top);
        assert_eq!(
            outline(&mut app),
            (BlockBox::single(BlockPos::new(1, 3, 1)), INVALID_COLOR)
        );
        assert!(
            app.world()
                .resource::<Editor>()
                .status
                .contains("above Layer Slice")
        );
        release(&mut app);
        app.update();
        assert_eq!(block_at(&app, root, BlockPos::new(1, 3, 1)), air);

        press(&mut app);
        aim(&mut app, BlockPos::new(1, 0, 0), BlockFace::West);
        app.world_mut().write_message(MouseWheel {
            unit: MouseScrollUnit::Line,
            x: 0.0,
            y: 3.0,
            window: Entity::PLACEHOLDER,
            phase: bevy::input::touch::TouchPhase::Moved,
        });
        aim(&mut app, BlockPos::new(5, 1, 5), BlockFace::Top);
        let fill = BlockBox::from_corners(BlockPos::default(), BlockPos::new(5, 5, 5));
        assert_eq!(outline(&mut app), (fill, INVALID_COLOR));
        release(&mut app);
        aim(&mut app, BlockPos::new(5, 1, 5), BlockFace::Top);
        assert_eq!(outline(&mut app), (fill, INVALID_COLOR));
        app.update();
        assert_eq!(block_at(&app, root, BlockPos::new(5, 2, 5)), air);
        assert_eq!(block_at(&app, root, BlockPos::new(5, 5, 5)), air);
        assert_eq!(app.world().get::<EditQueue>(root).unwrap().undo_len(), 1);

        // A flood fill follows connected blocks only as far as the slice.
        let lower = BlockPos::new(6, 2, 6);
        let upper = BlockPos::new(6, 3, 6);
        let grass = block_at(&app, root, BlockPos::default());
        let mut queue = app.world_mut().get_mut::<EditQueue>(root).unwrap();
        queue.push(RegionModify::single(lower, grass.clone()));
        queue.push(RegionModify::single(upper, grass.clone()));
        app.update();
        app.update();
        app.world_mut().resource_mut::<Tools>().tool = Tool::Flood;
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ShiftLeft);
        press(&mut app);
        aim(&mut app, lower, BlockFace::Top);
        release(&mut app);
        app.update();
        assert_eq!(block_at(&app, root, lower), air);
        assert_eq!(block_at(&app, root, upper), grass);
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn clicks_place_blocks_from_the_palette_and_undo_removes_them() {
        use bevy::ecs::system::RunSystemOnce;
        use bones_cubed::world::picking::HoveredBlock;
        use bones_cubed::world::pos::BlockFace;

        use crate::palette::{Palette, build_palette};
        use crate::tools::{Tools, use_tools};

        let dir = temp_dir();
        let path = dir.join("tools.sqlite");
        let mut app = editor();
        app.add_message::<NekoEvent>();
        init_tool_input(&mut app);
        select(
            &mut app,
            &path,
            Some(NewWorld {
                size: UVec3::ONE,
                floor_height: 1,
                floor: Some("<block:terrain:grass>".into()),
                lock_chunks: false,
            }),
        );
        wait(&mut app, "new world", settled);
        let root = open_world(&mut app);
        app.world_mut().run_system_once(build_palette).unwrap();
        let palette = app.world().resource::<Palette>();
        let entry = palette.selected().expect("the palette has blocks").clone();
        assert!(palette.entries.iter().all(|entry| entry.pack == "terrain"));

        // A click on top of the floor places the selected block above it.
        let above = BlockPos::new(0, 1, 0);
        let air = block_at(&app, root, above);
        // Registered once, so the tool keeps its drag between frames.
        let tools_system = app.world_mut().register_system(use_tools);
        let use_tools_once = |app: &mut App, pos: BlockPos| {
            app.world_mut()
                .get_mut::<PickableWorld>(root)
                .unwrap()
                .hovered = Some(HoveredBlock {
                pos,
                face: BlockFace::Top,
            });
            app.world_mut().run_system(tools_system).unwrap();
            let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
            mouse.clear();
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.clear();
        };
        let floor = BlockPos::new(0, 0, 0);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        use_tools_once(&mut app, floor);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        use_tools_once(&mut app, floor);
        wait(&mut app, "placed block", |world| {
            world.get::<EditQueue>(root).unwrap().undo_len() == 1
        });
        assert_eq!(block_at(&app, root, above), entry.block);

        // Ctrl+Z undoes it.
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::ControlLeft);
        keys.press(KeyCode::KeyZ);
        use_tools_once(&mut app, floor);
        wait(&mut app, "undone block", |world| {
            world.get::<EditQueue>(root).unwrap().redo_len() == 1
        });
        assert_eq!(block_at(&app, root, above), air);
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.release(KeyCode::ControlLeft);
        keys.release(KeyCode::KeyZ);

        // A cube dragged from (0, 1, 0) to (2, 1, 0), raised two blocks with
        // the wheel.
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        use_tools_once(&mut app, floor);
        app.world_mut()
            .write_message(bevy::input::mouse::MouseWheel {
                unit: bevy::input::mouse::MouseScrollUnit::Line,
                x: 0.0,
                y: 2.0,
                window: Entity::PLACEHOLDER,
                phase: bevy::input::touch::TouchPhase::Moved,
            })
            .unwrap();
        use_tools_once(&mut app, BlockPos::new(2, 0, 0));
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        use_tools_once(&mut app, BlockPos::new(2, 0, 0));
        wait(&mut app, "cube", |world| {
            world.get::<EditQueue>(root).unwrap().undo_len() == 1
        });
        for (pos, block) in [
            (BlockPos::new(0, 1, 0), &entry.block),
            (BlockPos::new(2, 3, 0), &entry.block),
            (BlockPos::new(2, 4, 0), &air),
            (BlockPos::new(3, 1, 0), &air),
        ] {
            assert_eq!(&block_at(&app, root, pos), block, "{pos:?}");
        }

        // Select the cube's blocks, copy them and paste them elsewhere.
        use crate::clipboard::{Clipboard, use_clipboard};
        let clipboard_system = app.world_mut().register_system(use_clipboard);
        let run_both = |app: &mut App, pos: BlockPos| {
            app.world_mut()
                .get_mut::<PickableWorld>(root)
                .unwrap()
                .hovered = Some(HoveredBlock {
                pos,
                face: BlockFace::Top,
            });
            app.world_mut().run_system(clipboard_system).unwrap();
            use_tools_once(app, pos);
        };
        app.world_mut().resource_mut::<Tools>().mode = crate::tools::ToolMode::Select;
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        run_both(&mut app, BlockPos::new(0, 1, 0));
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        run_both(&mut app, BlockPos::new(2, 3, 0));
        let selection = app.world().resource::<Clipboard>().selection;
        assert_eq!(
            selection.map(|selection| selection.size()),
            Some(UVec3::new(3, 3, 1))
        );

        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::ControlLeft);
        keys.press(KeyCode::KeyC);
        run_both(&mut app, BlockPos::new(0, 0, 5));
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::ControlLeft);
        keys.press(KeyCode::KeyV);
        // Ctrl+V lines the paste up in front of the hovered block.
        run_both(&mut app, BlockPos::new(0, 0, 5));
        assert!(app.world().resource::<Clipboard>().is_pasting());
        let previews = |app: &mut App| {
            app.world_mut()
                .query_filtered::<Entity, (With<BWorld>, Without<PickableWorld>)>()
                .iter(app.world())
                .count()
        };
        app.update();
        assert_eq!(previews(&mut app), 1, "the paste shows as a second world");
        let preview = app
            .world_mut()
            .query_filtered::<Entity, (With<BWorld>, Without<PickableWorld>)>()
            .single(app.world())
            .unwrap();
        wait(&mut app, "preview blocks", |world| {
            world.get::<EditQueue>(preview).unwrap().is_idle()
        });
        assert_eq!(block_at(&app, preview, BlockPos::new(0, 0, 0)), entry.block);
        // Clicks move the paste instead of using the tool.
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        run_both(&mut app, BlockPos::new(4, 0, 4));
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        let undo_before = app.world().get::<EditQueue>(root).unwrap().undo_len();
        assert_eq!(undo_before, 1, "the click placed nothing");

        // Enter pastes and removes the preview world.
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::Enter);
        run_both(&mut app, BlockPos::new(4, 0, 4));
        wait(&mut app, "paste", |world| {
            world.get::<EditQueue>(root).unwrap().undo_len() == 2
        });
        assert!(!app.world().resource::<Clipboard>().is_pasting());
        assert_eq!(previews(&mut app), 0);
        // The cube's column at x = 0..=2, y = 1..=3 now also stands at 4, 1, 4.
        for (pos, block) in [
            (BlockPos::new(4, 1, 4), &entry.block),
            (BlockPos::new(6, 3, 4), &entry.block),
            (BlockPos::new(7, 1, 4), &air),
            (BlockPos::new(4, 4, 4), &air),
        ] {
            assert_eq!(&block_at(&app, root, pos), block, "pasted {pos:?}");
        }

        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Waits for the edit queue of `world` to finish, then runs a frame.
    fn finish_edits(app: &mut App, world: Entity) {
        wait(app, "edits", |ecs| {
            ecs.get::<EditQueue>(world).unwrap().is_idle()
        });
        app.update();
    }

    fn answer(app: &mut App, answer: Answer) {
        assert_eq!(app.world().resource::<Editor>().dialog, Dialog::Unsaved);
        let mut editor = app.world_mut().resource_mut::<Editor>();
        editor.dialog = Dialog::None;
        editor.answer = Some(answer);
    }

    #[test]
    fn unsaved_schematics_are_saved_or_kept_before_another_file_opens() {
        use bones_cubed::edit::edit::RegionModify;
        use bones_cubed::schematic::schematic::Schematic;

        use crate::clipboard::read_schematic;
        use crate::schematic_doc::{MarkerBlocks, update_schematic};

        let dir = temp_dir();
        let (first, second) = (dir.join("first.b3schem"), dir.join("second.b3schem"));
        let mut app = editor();
        app.register_asset_source(
            "editor",
            AssetSourceBuilder::platform_default(
                concat!(env!("CARGO_MANIFEST_DIR"), "/assets"),
                None,
            ),
        );
        let markers = MarkerBlocks::load(app.world().resource::<AssetServer>());
        app.insert_resource(markers)
            .add_message::<NekoEvent>()
            .init_resource::<neko_maid::NekoFocus>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_systems(
                Update,
                (update_schematic, track_modified)
                    .chain()
                    .after(update_document),
            );
        let registry = app.world().resource::<ContentRegistry>();
        let block = |name: &str| {
            registry
                .handle(&name.parse().unwrap())
                .unwrap()
                .clone()
                .typed::<Block>()
        };
        let (dirt, air) = (block("<block:terrain:dirt>"), block("<block:terrain:air>"));
        let bytes = Schematic::new(UVec3::new(2, 2, 2), air.clone())
            .to_file(registry)
            .unwrap()
            .encode()
            .unwrap();
        std::fs::write(&first, &bytes).unwrap();
        std::fs::write(&second, &bytes).unwrap();

        select(&mut app, &first, None);
        wait(&mut app, "filled schematic", |world| {
            world.resource::<Editor>().idle_world().is_some()
        });
        let root = open_world(&mut app);
        app.update();
        assert!(!app.world().resource::<Editor>().modified);

        // An edit modifies the document; undoing it does not.
        let modified = |app: &App| app.world().resource::<Editor>().modified;
        let edit = |app: &mut App| {
            app.world_mut()
                .get_mut::<EditQueue>(root)
                .unwrap()
                .push(RegionModify::single(BlockPos::new(1, 1, 1), dirt.clone()));
            finish_edits(app, root);
        };
        edit(&mut app);
        assert!(modified(&app));
        app.world_mut().get_mut::<EditQueue>(root).unwrap().undo();
        finish_edits(&mut app, root);
        assert!(!modified(&app));
        app.world_mut().get_mut::<EditQueue>(root).unwrap().redo();
        finish_edits(&mut app, root);
        assert!(modified(&app));

        // Opening another file asks first. Cancel keeps the document.
        select(&mut app, &second, None);
        answer(&mut app, Answer::Cancel);
        app.update();
        assert_eq!(open_world(&mut app), root);
        assert!(modified(&app));

        // Save writes the file, then the other one opens.
        select(&mut app, &second, None);
        answer(&mut app, Answer::Save);
        wait(&mut app, "second schematic", |world| {
            let editor = world.resource::<Editor>();
            editor.idle_world().is_some_and(|world| world != root)
        });
        let saved = read_schematic(&first, app.world().resource::<ContentRegistry>()).unwrap();
        assert_eq!(saved.block(UVec3::new(1, 1, 1)), Some(&dirt));
        assert!(!modified(&app));

        // Closing an unchanged schematic does not ask.
        select(&mut app, &first, None);
        assert_eq!(app.world().resource::<Editor>().dialog, Dialog::None);
    }

    #[test]
    fn unsaved_worlds_are_saved_or_dropped_on_close_and_quit() {
        use bones_cubed::edit::edit::RegionModify;

        let dir = temp_dir();
        let path = dir.join("unsaved.sqlite");
        let mut app = editor();
        app.add_systems(Update, track_modified.after(update_document));
        // The tests' editor has auto-save off.
        select(
            &mut app,
            &path,
            Some(NewWorld {
                size: UVec3::new(1, 1, 1),
                floor_height: 1,
                floor: Some("<block:terrain:grass>".into()),
                lock_chunks: false,
            }),
        );
        wait(&mut app, "new world", settled);
        let root = open_world(&mut app);
        wait(&mut app, "saved new world", |world| {
            let modified =
                world.resource_scope(|world, editor: Mut<Editor>| is_modified(world, &editor));
            !modified && !world.get::<SqliteWorld>(root).unwrap().is_saving()
        });
        let registry = app.world().resource::<ContentRegistry>();
        let dirt = registry
            .handle(&"<block:terrain:dirt>".parse().unwrap())
            .unwrap()
            .clone()
            .typed::<Block>();
        let grass = block_at(&app, root, BlockPos::new(0, 0, 0));
        let edit = |app: &mut App, root: Entity, block: &Handle<Block>| {
            app.world_mut()
                .get_mut::<EditQueue>(root)
                .unwrap()
                .push(RegionModify::single(BlockPos::new(0, 0, 0), block.clone()));
            finish_edits(app, root);
            assert!(app.world().resource::<Editor>().modified);
        };

        // Don't Save drops the change.
        edit(&mut app, root, &dirt);
        select(&mut app, &path, None);
        answer(&mut app, Answer::Discard);
        wait(&mut app, "reopened world", |world| {
            let open = world.resource::<Editor>().active_world;
            settled(world) && open.is_some_and(|open| open != root)
        });
        let root = open_world(&mut app);
        assert_eq!(block_at(&app, root, BlockPos::new(0, 0, 0)), grass);

        // Save keeps it.
        edit(&mut app, root, &dirt);
        select(&mut app, &path, None);
        answer(&mut app, Answer::Save);
        wait(&mut app, "reopened world", |world| {
            let open = world.resource::<Editor>().active_world;
            settled(world) && open.is_some_and(|open| open != root)
        });
        let root = open_world(&mut app);
        assert_eq!(block_at(&app, root, BlockPos::new(0, 0, 0)), dirt);

        // Closing the window asks too, then closes the world and the editor.
        edit(&mut app, root, &grass);
        app.world_mut().resource_mut::<Editor>().quit_requested = true;
        app.update();
        answer(&mut app, Answer::Cancel);
        app.update();
        assert!(app.should_exit().is_none());
        app.world_mut().resource_mut::<Editor>().quit_requested = true;
        app.update();
        answer(&mut app, Answer::Save);
        wait(&mut app, "editor to close", |world| {
            !world.resource::<Messages<AppExit>>().is_empty()
        });
        assert!(app.world().get::<SqliteWorld>(root).is_none());
    }

    #[test]
    fn schematics_open_with_their_markers_and_save_back() {
        use bones_cubed::edit::edit::RegionModify;
        use bones_cubed::schematic::format::SchematicFile;
        use bones_cubed::schematic::marker::SchematicMarker;
        use bones_cubed::schematic::schematic::Schematic;

        use crate::palette::Palette;
        use crate::schematic_doc::{MarkerBlocks, show_layer_palette, update_schematic};

        let dir = temp_dir();
        let path = dir.join("house.b3schem");
        let mut app = editor();
        app.register_asset_source(
            "editor",
            AssetSourceBuilder::platform_default(
                concat!(env!("CARGO_MANIFEST_DIR"), "/assets"),
                None,
            ),
        );
        let markers = MarkerBlocks::load(app.world().resource::<AssetServer>());
        app.insert_resource(markers)
            .init_resource::<Palette>()
            .add_message::<NekoEvent>()
            .init_resource::<neko_maid::NekoFocus>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_systems(
                Update,
                (update_schematic, show_layer_palette)
                    .chain()
                    .after(update_document),
            );

        let registry = app.world().resource::<ContentRegistry>();
        let block = |name: &str| {
            registry
                .handle(&name.parse().unwrap())
                .unwrap()
                .clone()
                .typed::<Block>()
        };
        let (dirt, grass, air) = (
            block("<block:terrain:dirt>"),
            block("<block:terrain:grass>"),
            block("<block:terrain:air>"),
        );
        let mut schematic = Schematic::new(UVec3::new(3, 2, 18), air.clone());
        schematic.set_block(UVec3::new(0, 0, 0), &dirt);
        schematic.set_block(UVec3::new(2, 1, 17), &grass);
        schematic.set_marker(UVec3::new(1, 0, 0), Some(SchematicMarker::AnySolid));
        let bytes = schematic.to_file(registry).unwrap().encode().unwrap();
        std::fs::write(&path, bytes).unwrap();

        select(&mut app, &path, None);
        wait(&mut app, "filled schematic", |world| {
            world.resource::<Editor>().idle_world().is_some()
        });
        let root = open_world(&mut app);
        let editor = app.world().resource::<Editor>();
        let doc = editor.schematic.as_ref().unwrap();
        let (marker_world, bounds) = (doc.markers, doc.bounds);
        assert_eq!(bounds.size(), UVec3::new(3, 2, 18));
        assert_eq!(editor.edit_world(), Some(root));
        let marker_blocks = app.world().resource::<MarkerBlocks>();
        let any_solid = marker_blocks.block(SchematicMarker::AnySolid).clone();
        let any = marker_blocks.block(SchematicMarker::Any).clone();
        assert_eq!(block_at(&app, root, BlockPos::new(0, 0, 0)), dirt);
        assert_eq!(block_at(&app, root, BlockPos::new(2, 1, 17)), grass);
        assert_eq!(block_at(&app, root, BlockPos::new(1, 0, 0)), air);
        assert_eq!(
            block_at(&app, marker_world, BlockPos::new(1, 0, 0)),
            any_solid
        );
        for world in [root, marker_world] {
            let queue = app.world().get::<EditQueue>(world).unwrap();
            assert_eq!(queue.undo_len(), 0, "the fill is not undoable");
            assert_eq!(queue.limit(), Some(bounds));
        }

        // The markers layer edits the marker world.
        app.world_mut().write_message(NekoEvent {
            tree: Entity::PLACEHOLDER,
            element: None,
            value: Value::dict([
                ("name", Value::from("layer")),
                ("value", Value::from("markers")),
            ]),
        });
        app.update();
        let editor = app.world().resource::<Editor>();
        assert_eq!(editor.edit_world(), Some(marker_world));
        assert_eq!(
            app.world().get::<Visibility>(marker_world),
            Some(&Visibility::Inherited)
        );
        let palette = app.world().resource::<Palette>();
        assert_eq!(palette.entries.len(), 4);
        assert_eq!(palette.entries[0].block, any);

        // Edits stay inside the box.
        let mut queue = app.world_mut().get_mut::<EditQueue>(marker_world).unwrap();
        queue.push(RegionModify::single(BlockPos::new(2, 1, 17), any.clone()));
        queue.push(RegionModify::single(BlockPos::new(3, 0, 0), any.clone()));
        let mut queue = app.world_mut().get_mut::<EditQueue>(root).unwrap();
        queue.push(RegionModify::single(BlockPos::new(1, 1, 1), dirt.clone()));
        wait(&mut app, "edits", |world| {
            [root, marker_world]
                .iter()
                .all(|world_entity| world.get::<EditQueue>(*world_entity).unwrap().is_idle())
        });

        // Ctrl+S writes both layers back.
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::ControlLeft);
        keys.press(KeyCode::KeyS);
        app.update();
        let status = &app.world().resource::<Editor>().status;
        assert!(status.starts_with("Saved"), "{status}");
        let file = SchematicFile::decode(&std::fs::read(&path).unwrap()).unwrap();
        let saved = Schematic::from_file(&file, app.world().resource::<ContentRegistry>()).unwrap();
        assert_eq!(saved.size(), UVec3::new(3, 2, 18));
        assert_eq!(saved.block(UVec3::new(0, 0, 0)), Some(&dirt));
        assert_eq!(saved.block(UVec3::new(1, 1, 1)), Some(&dirt));
        assert_eq!(
            saved.marker(UVec3::new(1, 0, 0)),
            Some(SchematicMarker::AnySolid)
        );
        assert_eq!(
            saved.marker(UVec3::new(2, 1, 17)),
            Some(SchematicMarker::Any)
        );
        let marked = saved
            .cells()
            .filter(|(_, _, marker)| marker.is_some())
            .count();
        assert_eq!(marked, 2);

        // Opening a world closes both of the schematic's worlds.
        let world_path = dir.join("after.sqlite");
        select(&mut app, &world_path, Some(NewWorld::default()));
        wait(&mut app, "world", settled);
        app.update();
        assert!(app.world().get_entity(marker_world).is_err());
        assert!(app.world().get_entity(root).is_err());
        assert!(app.world().resource::<Editor>().schematic.is_none());
        assert!(!app.world().resource::<Palette>().is_swapped());

        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_paste_preview_shows_what_markers_keep() {
        use bevy::ecs::system::RunSystemOnce;
        use bones_cubed::schematic::marker::SchematicMarker;
        use bones_cubed::schematic::schematic::Schematic;

        use crate::clipboard::{Clipboard, use_clipboard};

        let dir = temp_dir();
        let path = dir.join("paste.sqlite");
        let mut app = editor();
        app.init_resource::<Clipboard>()
            .add_message::<NekoEvent>()
            .init_resource::<neko_maid::NekoFocus>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ButtonInput<KeyCode>>();
        // A grass floor at y = 0.
        select(
            &mut app,
            &path,
            Some(NewWorld {
                size: UVec3::ONE,
                floor_height: 1,
                floor: Some("<block:terrain:grass>".into()),
                lock_chunks: false,
            }),
        );
        wait(&mut app, "new world", settled);
        open_world(&mut app);
        let registry = app.world().resource::<ContentRegistry>();
        let dirt = registry
            .handle(&"<block:terrain:dirt>".parse().unwrap())
            .unwrap()
            .clone()
            .typed::<Block>();
        let air = app
            .world()
            .resource::<bones_cubed::world::builtin::BuiltinContent>()
            .air()
            .clone();

        // A dirt column that keeps solid blocks.
        let mut schematic = Schematic::new(UVec3::new(1, 2, 1), dirt.clone());
        for y in 0 .. 2 {
            schematic.set_marker(UVec3::new(0, y, 0), Some(SchematicMarker::AnySolid));
        }
        // The clipboard clears pastes when it first sees the world.
        app.world_mut().run_system_once(use_clipboard).unwrap();
        app.world_mut()
            .resource_mut::<Clipboard>()
            .paste_for_test(Arc::new(schematic), BlockPos::new(0, 0, 0));
        let preview_cells = |app: &mut App| {
            app.world_mut().run_system_once(use_clipboard).unwrap();
            app.update();
            let preview = app.world().resource::<Clipboard>().preview().unwrap();
            wait(app, "preview", |world| {
                world.get::<EditQueue>(preview).unwrap().is_idle()
            });
            [0, 1].map(|y| block_at(app, preview, BlockPos::new(0, y, 0)))
        };
        // The grass stays, so the preview shows nothing there.
        assert_eq!(preview_cells(&mut app), [air.clone(), dirt.clone()]);

        // One block up, both cells are over air and get dirt.
        app.world_mut().write_message(NekoEvent {
            tree: Entity::PLACEHOLDER,
            element: None,
            value: Value::dict([
                ("name", Value::from("paste-action")),
                ("value", Value::from("y+")),
            ]),
        });
        assert_eq!(preview_cells(&mut app), [dirt.clone(), dirt.clone()]);

        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn creating_a_world_replaces_the_chosen_file() {
        let dir = temp_dir();
        let path = dir.join("taken.sqlite");
        let mut app = editor();
        // An old world with grass, then a new one at the same path without.
        for floor in [Some("<block:terrain:grass>".to_owned()), None] {
            select(
                &mut app,
                &path,
                Some(NewWorld {
                    size: UVec3::ONE,
                    floor,
                    ..default()
                }),
            );
            wait(&mut app, "new world", settled);
            open_world(&mut app);
        }
        // Close it, and leave a stale journal next to it.
        select(
            &mut app,
            &dir.join("other.sqlite"),
            Some(NewWorld::default()),
        );
        wait(&mut app, "other world", settled);
        let mut wal = path.as_os_str().to_owned();
        wal.push("-wal");
        std::fs::write(&wal, b"not a journal").unwrap();
        select(
            &mut app,
            &path,
            Some(NewWorld {
                size: UVec3::ONE,
                floor: Some("<block:terrain:grass>".to_owned()),
                ..default()
            }),
        );
        wait(&mut app, "replaced world", settled);
        let root = open_world(&mut app);
        let grass = app
            .world()
            .resource::<ContentRegistry>()
            .handle(&"<block:terrain:grass>".parse().unwrap())
            .unwrap()
            .clone()
            .typed::<Block>();
        assert_eq!(block_at(&app, root, BlockPos::new(0, 0, 0)), grass);

        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn opening_a_world_without_the_loaded_packs_asks_first() {
        let dir = temp_dir();
        let path = dir.join("empty.sqlite");
        let mut app = editor();
        // No floor: nothing from the terrain pack is saved.
        select(
            &mut app,
            &path,
            Some(NewWorld {
                size: UVec3::ONE,
                floor: None,
                ..default()
            }),
        );
        wait(&mut app, "new world", settled);
        open_world(&mut app);

        for accept in [false, true] {
            select(&mut app, &path, None);
            wait(&mut app, "unlisted packs dialog", settled);
            let editor = app.world().resource::<Editor>();
            assert_eq!(editor.dialog, Dialog::UnlistedPacks(vec!["terrain".into()]));
            assert!(editor.active_world.is_none());
            let mut editor = app.world_mut().resource_mut::<Editor>();
            editor.dialog = Dialog::None;
            editor.pending.as_mut().unwrap().confirmed = Some(accept);
            wait(&mut app, "answer", settled);
            let editor = app.world().resource::<Editor>();
            if accept {
                open_world(&mut app);
            } else {
                assert!(editor.active_world.is_none());
                assert!(
                    editor.status.starts_with("Did not open"),
                    "{}",
                    editor.status
                );
            }
        }

        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
