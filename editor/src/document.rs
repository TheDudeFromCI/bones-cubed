use std::fs::OpenOptions;
use std::path::PathBuf;

use bevy::prelude::*;
use bevy::tasks::futures::check_ready;
use bevy::tasks::{IoTaskPool, Task};
use bones_cubed::sqlite::{SqliteWorld, WorldFileEvent, list_world_chunks};
use bones_cubed::world::pos::ChunkPos;
use bones_cubed::world::world::BWorld;
use neko_maid::prelude::*;
use rfd::AsyncFileDialog;

use crate::{EditorAssets, camera_transform, orbit_camera};

const MAX_IN_FLIGHT: usize = 32;

#[derive(Resource)]
pub(crate) struct Editor {
    camera: Entity,
    active_world: Option<Entity>,
    dialog: Option<Task<Result<Option<Selection>, String>>>,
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
            pending: None,
            world_name: "No world open".into(),
            status: String::new(),
        }
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.dialog.is_some() || self.pending.is_some()
    }
}

struct Selection {
    path: PathBuf,
    create: bool,
    chunks: Vec<ChunkPos>,
}

struct PendingWorld {
    root: Entity,
    previous_file: Option<SqliteWorld>,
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
            file.load(pos);
            self.in_flight += 1;
        }
    }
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

async fn select_file(create: bool) -> Result<Option<Selection>, String> {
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
    let Some(file) = file else {
        return Ok(None);
    };
    let mut path = file.path().to_path_buf();
    let chunks = if create {
        if path.extension().is_none() {
            path.set_extension("sqlite");
        }
        Vec::new()
    } else {
        list_world_chunks(&path)
            .map_err(|error| format!("Could not read {}: {error}", path.display()))?
    };
    Ok(Some(Selection {
        path,
        create,
        chunks,
    }))
}

pub(crate) fn update_document(world: &mut World) {
    if !world.resource::<Editor>().is_busy() {
        return;
    }
    world.resource_scope(|world, mut editor: Mut<Editor>| {
        if let Some(result) = editor.dialog.as_mut().and_then(check_ready) {
            editor.dialog = None;
            match result {
                Ok(Some(selection)) => {
                    if let Err(error) = open_selection(world, &mut editor, selection) {
                        report_error(&mut editor, error);
                    }
                }
                Ok(None) => {}
                Err(error) => report_error(&mut editor, error),
            }
        }
        if editor.pending.is_some() {
            poll_world(world, &mut editor);
        }
    });
}

fn open_selection(
    world: &mut World,
    editor: &mut Editor,
    selection: Selection,
) -> Result<(), String> {
    let Selection {
        path,
        create,
        mut chunks,
    } = selection;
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
    let air = assets.air.clone();
    let file = if create {
        SqliteWorld::open(&path, root, air)
    } else {
        SqliteWorld::open_existing(&path, root, air, assets.pack_options())
    };
    let file = match file {
        Ok(file) => file,
        Err(error) => {
            world.despawn(root);
            return Err(format!("Could not open {}: {error}", path.display()));
        }
    };

    let previous_file = world.remove_resource::<SqliteWorld>();
    world.insert_resource(file);
    let framing = frame_chunks(&chunks);
    chunks.reverse();
    editor.status = if create {
        "Creating world..."
    } else {
        "Opening world..."
    }
    .into();
    editor.pending = Some(PendingWorld {
        root,
        previous_file,
        path,
        chunks,
        in_flight: 0,
        framing,
        created: create,
    });
    Ok(())
}

fn poll_world(world: &mut World, editor: &mut Editor) {
    let mut file = world.resource_mut::<SqliteWorld>();
    let pending = editor.pending.as_mut().unwrap();
    let mut ready = false;
    let mut failure = None;
    while let Some(event) = file.poll() {
        match event {
            WorldFileEvent::Opened(Ok(())) => pending.load_more(&mut file),
            WorldFileEvent::Loaded(_, Ok(_)) => {
                pending.in_flight -= 1;
                pending.load_more(&mut file);
            }
            WorldFileEvent::Opened(Err(error))
            | WorldFileEvent::Loaded(_, Err(error))
            | WorldFileEvent::FixedActorFailed(_, error) => {
                failure = Some(error);
                break;
            }
            _ => continue,
        }
        ready = pending.in_flight == 0 && pending.chunks.is_empty();
    }

    if let Some(error) = failure {
        let pending = editor.pending.take().unwrap();
        world.remove_resource::<SqliteWorld>();
        despawn_world(world, pending.root);
        if let Some(previous_file) = pending.previous_file {
            world.insert_resource(previous_file);
        }
        report_error(
            editor,
            format!("Could not open {}: {error}", pending.path.display()),
        );
    } else if ready {
        let pending = editor.pending.take().unwrap();
        // Drop the old file before despawning its world. A live SQLite
        // connection interprets a direct chunk despawn as an actor deletion.
        drop(pending.previous_file);
        if let Some(old) = editor.active_world.replace(pending.root) {
            despawn_world(world, old);
        }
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
