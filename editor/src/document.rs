use std::fs::OpenOptions;
use std::path::PathBuf;
use std::sync::Arc;

use bevy::prelude::*;
use bevy::tasks::futures::check_ready;
use bevy::tasks::{IoTaskPool, Task};
use bones_cubed::block::asset::Block;
use bones_cubed::common::ContentId;
use bones_cubed::sqlite::{RequestId, SqliteWorld, WorldFileEvent};
use bones_cubed::world::bounds::WorldBounds;
use bones_cubed::world::generator::{FlatGenerator, WorldGenerator};
use bones_cubed::world::pack::ContentRegistry;
use bones_cubed::world::pos::ChunkPos;
use bones_cubed::world::world::BWorld;
use neko_maid::prelude::*;
use rfd::AsyncFileDialog;

use crate::{EditorAssets, camera_transform, orbit_camera};

const MAX_IN_FLIGHT: usize = 32;

// Placeholder new-world settings until the new world dialog exists: a 5×2×5
// chunk world with one layer of floor.
const NEW_WORLD_CORNERS: [ChunkPos; 2] = [
    ChunkPos(IVec3::new(-2, 0, -2)),
    ChunkPos(IVec3::new(2, 1, 2)),
];
const NEW_WORLD_FLOOR: &str = "<block:terrain:grass>";
const NEW_WORLD_FLOOR_HEIGHT: u32 = 1;

#[derive(Resource)]
pub(crate) struct Editor {
    camera: Entity,
    active_world: Option<Entity>,
    dialog: Option<Task<Option<Selection>>>,
    closing: Option<ClosingWorld>,
    pending: Option<PendingWorld>,
    pub(crate) world_name: String,
    pub(crate) status: String,
}

impl Editor {
    pub(crate) fn new(camera: Entity) -> Self {
        Self {
            camera,
            active_world: None,
            dialog: None,
            closing: None,
            pending: None,
            world_name: "No world open".into(),
            status: String::new(),
        }
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.dialog.is_some() || self.closing.is_some() || self.pending.is_some()
    }
}

struct Selection {
    path: PathBuf,
    create: bool,
}

/// The open world is closing before the selected one opens.
struct ClosingWorld {
    request: RequestId,
    next: Selection,
}

struct PendingWorld {
    root: Entity,
    path: PathBuf,
    chunks: Vec<ChunkPos>,
    in_flight: usize,
    framing: (Vec3, f32),
    created: bool,
}

impl PendingWorld {
    fn load_more(&mut self, file: &mut SqliteWorld) {
        while self.in_flight < MAX_IN_FLIGHT {
            let Some(pos) = self.chunks.pop() else { break };
            // A new world creates its chunks; an existing one loads them.
            if self.created {
                file.request_chunk(pos);
            } else {
                file.load(pos);
            }
            self.in_flight += 1;
        }
    }

    /// Sets the placeholder size and generator of a new world.
    fn set_up_new_world(
        &mut self,
        file: &mut SqliteWorld,
        floor: Option<Arc<dyn WorldGenerator>>,
    ) -> Result<(), String> {
        let bounds = WorldBounds::from_corners(NEW_WORLD_CORNERS[0], NEW_WORLD_CORNERS[1]);
        file.set_bounds(Some(bounds))
            .map_err(|error| error.to_string())?;
        if floor.is_none() {
            warn!("{NEW_WORLD_FLOOR} is not loaded; the new world has no floor");
        }
        file.set_generator(floor)
            .map_err(|error| error.to_string())?;
        self.chunks = bounds.chunks().collect();
        Ok(())
    }
}

/// The floor generator for new worlds, if its block is loaded.
fn new_world_floor(world: &World) -> Option<Arc<dyn WorldGenerator>> {
    let registry = world.resource::<ContentRegistry>();
    let id: ContentId = NEW_WORLD_FLOOR.parse().ok()?;
    let block = registry.handle(&id)?.clone().try_typed::<Block>().ok()?;
    let floor = FlatGenerator::new(registry, block, NEW_WORLD_FLOOR_HEIGHT).ok()?;
    Some(Arc::new(floor))
}

pub(crate) fn choose_world(mut events: MessageReader<NekoEvent>, mut editor: ResMut<Editor>) {
    for event in events.read() {
        let Value::String(action) = &event.value else {
            continue;
        };
        let create = match action.as_ref() {
            "open" => false,
            "new" => true,
            _ => continue,
        };
        if !editor.is_busy() {
            editor.status.clear();
            editor.dialog = Some(IoTaskPool::get().spawn(select_file(create)));
        }
    }
}

async fn select_file(create: bool) -> Option<Selection> {
    let dialog = AsyncFileDialog::new()
        .add_filter("Bones³ world", &["sqlite", "sqlite3", "db", "world"])
        .add_filter("All files", &["*"]);
    let file = if create {
        dialog
            .set_title("Create World")
            .set_file_name("untitled.sqlite")
            .save_file()
            .await
    } else {
        dialog.set_title("Open World").pick_file().await
    };
    let mut path = file?.path().to_path_buf();
    if create && path.extension().is_none() {
        path.set_extension("sqlite");
    }
    Some(Selection { path, create })
}

pub(crate) fn update_document(world: &mut World) {
    if !world.resource::<Editor>().is_busy() {
        return;
    }
    world.resource_scope(|world, mut editor: Mut<Editor>| {
        if let Some(selection) = editor.dialog.as_mut().and_then(check_ready) {
            editor.dialog = None;
            if let Some(selection) = selection {
                start_switch(world, &mut editor, selection);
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

/// Closes the open world, if any, before opening the selected one.
fn start_switch(world: &mut World, editor: &mut Editor, selection: Selection) {
    let file = editor
        .active_world
        .and_then(|root| world.get_mut::<SqliteWorld>(root));
    match file {
        Some(mut file) => {
            editor.status = "Closing world...".into();
            editor.closing = Some(ClosingWorld {
                request: file.close(),
                next: selection,
            });
        }
        None => {
            if let Err(error) = open_selection(world, editor, selection) {
                report_error(editor, error);
            }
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
    if let Err(error) = open_selection(world, editor, closing.next) {
        report_error(editor, error);
    }
}

fn open_selection(
    world: &mut World,
    editor: &mut Editor,
    selection: Selection,
) -> Result<(), String> {
    let Selection { path, create } = selection;
    if create {
        // Reserve the path without reopening or overwriting someone else's
        // world.
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| format!("Could not create {}: {error}", path.display()))?;
    }
    let root = world.spawn((BWorld::default(), Visibility::Hidden)).id();
    let assets = world.resource::<EditorAssets>();
    let file = if create {
        SqliteWorld::open(&path)
    } else {
        SqliteWorld::open_existing(&path, assets.pack_options())
    };
    let file = match file {
        Ok(file) => file,
        Err(error) => {
            world.despawn(root);
            return Err(format!("Could not open {}: {error}", path.display()));
        }
    };

    world.entity_mut(root).insert(file);
    editor.status = if create {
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
        created: create,
    });
    Ok(())
}

fn poll_world(world: &mut World, editor: &mut Editor) {
    let pending = editor.pending.as_mut().unwrap();
    let floor = pending.created.then(|| new_world_floor(world)).flatten();
    let mut file = world.get_mut::<SqliteWorld>(pending.root).unwrap();
    let mut ready = false;
    let mut failure = None;
    while let Some(event) = file.poll() {
        match event {
            WorldFileEvent::Opened(Ok(())) => {
                if pending.created {
                    if let Err(error) = pending.set_up_new_world(&mut file, floor.clone()) {
                        failure = Some(error);
                        break;
                    }
                } else {
                    // The world file's chunk index is read when it opens.
                    pending.chunks = file.chunk_positions().collect();
                }
                pending.framing = frame_chunks(&pending.chunks);
                pending.load_more(&mut file);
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
        if pending.created {
            // Write the new world's settings and chunks right away.
            world
                .get_mut::<SqliteWorld>(pending.root)
                .unwrap()
                .save_world();
        }
        editor.active_world = Some(pending.root);
        world.entity_mut(pending.root).insert(Visibility::Visible);
        let (focus, distance) = pending.framing;
        world.entity_mut(editor.camera).insert((
            camera_transform(focus, distance),
            orbit_camera(focus),
            Projection::Perspective(PerspectiveProjection {
                far: (distance * 4.0).max(1000.0),
                ..default()
            }),
        ));
        editor.world_name = pending
            .path
            .file_name()
            .unwrap_or(pending.path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let action = if pending.created { "Created" } else { "Opened" };
        editor.status = format!("{action} {}", pending.path.display());
    }
}

fn despawn_world(world: &mut World, root: Entity) {
    // Chunk removal observers still need the BWorld while its children despawn.
    world.entity_mut(root).despawn_related::<Children>();
    world.despawn(root);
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
