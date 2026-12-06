#![cfg(feature = "sqlite")]

use std::num::NonZeroUsize;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use bevy::asset::AssetPlugin;
use bevy::asset::io::memory::{Dir, MemoryAssetReader};
use bevy::asset::io::{AssetSourceBuilder, AssetSourceId};
use bevy::ecs::system::RunSystemOnce;
#[cfg(feature = "render")]
use bevy::image::{CompressedImageFormats, ImageLoader, ImagePlugin};
use bevy::log::{tracing, tracing_subscriber};
#[cfg(feature = "render")]
use bevy::mesh::MeshPlugin;
#[cfg(feature = "render")]
use bevy::picking::backend::{PointerHits, ray::RayMap};
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bones_cubed::BonesCubedPlugin;
use bones_cubed::actor::scene::ActorInstance;
use bones_cubed::actor::{
    ActorState,
    ActorUuid,
    ActorVariety,
    RegisterActorStateExt,
    RegisterActorVarietyExt,
};
use bones_cubed::block::asset::Block;
use bones_cubed::sqlite::{
    AutoSave,
    PackLoadMode,
    PackLoadOptions,
    RequestId,
    SqliteWorld,
    SqliteWorldPlugin,
    Unsaved,
    WorldFileError,
    WorldFileEvent,
    copy_world,
    list_world_chunks,
};
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::fixed_actor::FixedActorTypes;
use bones_cubed::world::pack::Pack;
use bones_cubed::world::param::BChunkWriter;
use bones_cubed::world::pos::{BlockPos, ChunkPos, LocalPos};
use bones_cubed::world::world::BWorld;
use serde::{Deserialize, Serialize};

#[derive(Clone, Component, Default, Serialize, Deserialize, ActorState)]
#[actor_state(name = "health")]
struct Health(u32);

#[derive(Component, Default, Serialize, Deserialize, ActorState)]
#[actor_state(name = "legacy")]
struct Legacy(u32);

#[derive(Component, Serialize, Deserialize, ActorState)]
#[actor_state(name = "energy")]
struct Energy(u32);

impl Default for Energy {
    fn default() -> Self {
        Self(99)
    }
}

#[derive(Resource)]
struct Packs(Vec<Handle<Pack>>);

fn insert_asset_directory(root: &Dir, path: &Path) {
    for entry in path.read_dir().unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            insert_asset_directory(root, &path);
        } else {
            root.insert_asset(
                path.strip_prefix("assets").unwrap(),
                std::fs::read(&path).unwrap(),
            );
        }
    }
}

fn application(load_packs: bool) -> App {
    application_with_packs(load_packs, "1.0.0", false)
}

fn application_with_packs(load_packs: bool, terrain_version: &str, omit_content: bool) -> App {
    let root = Dir::default();
    for pack in ["assets/terrain", "assets/placement"] {
        insert_asset_directory(&root, Path::new(pack));
    }
    let mut terrain = include_str!("../assets/terrain/terrain.pack").replace(
        "version: \"1.0.0\"",
        &format!("version: {terrain_version:?}"),
    );
    if omit_content {
        terrain = terrain.replace("        \"<block:terrain:dirt>\",\n", "");
        let placement = include_str!("../assets/placement/placement.pack")
            .replace("        \"<actor:placement:proto>\",\n", "");
        root.insert_asset_text(Path::new("placement/placement.pack"), &placement);
    }
    root.insert_asset_text(Path::new("terrain/terrain.pack"), &terrain);
    root.insert_asset_text(
        Path::new("placement/actors/proto.actor"),
        r#"Actor(model: "<model:placement:proto>", variety: "living")"#,
    );
    root.insert_asset_text(
        Path::new("placement/actors/door.actor"),
        r#"Actor(model: "<model:placement:door1>", variety: "door", fixed: true, size: [1, 2, 1])"#,
    );
    let mut app = App::new();
    app.register_asset_source(
        AssetSourceId::Default,
        AssetSourceBuilder::new(move || Box::new(MemoryAssetReader { root: root.clone() })),
    );
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        #[cfg(feature = "render")]
        ImagePlugin::default(),
        #[cfg(feature = "render")]
        MeshPlugin,
        BonesCubedPlugin,
        SqliteWorldPlugin,
    ));
    #[cfg(feature = "render")]
    app.init_asset::<StandardMaterial>()
        .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
        .init_resource::<RayMap>()
        .add_message::<PointerHits>();
    app.register_actor_state::<Health>()
        .register_actor_variety(ActorVariety::new("living").with(Health(100)))
        .register_actor_variety(ActorVariety::new("door").with(Health(200)));

    if load_packs {
        let server = app.world().resource::<AssetServer>();
        let handles = vec![
            server.load("terrain/terrain.pack"),
            server.load("placement/placement.pack"),
        ];
        app.insert_resource(Packs(handles));
        spin(&mut app, |ecs| {
            let server = ecs.resource::<AssetServer>();
            ecs.resource::<Packs>().0.iter().all(|pack| {
                if let bevy::asset::RecursiveDependencyLoadState::Failed(error) =
                    server.recursive_dependency_load_state(pack.id())
                {
                    panic!("{error}");
                }
                server.is_loaded_with_dependencies(pack.id())
            })
        });
    }
    app
}

fn spin(app: &mut App, query: impl Fn(&mut World) -> bool) {
    let start = Instant::now();
    loop {
        app.update();
        if query(app.world_mut()) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "timed out");
        thread::sleep(Duration::from_millis(2));
    }
}

fn event(app: &mut App) -> WorldFileEvent {
    let start = Instant::now();
    loop {
        app.update();
        if let Some(event) = app.world_mut().resource_mut::<SqliteWorld>().poll() {
            return event;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "no world-file event"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

fn open(app: &mut App, path: &Path, parent: Entity, air: Handle<Block>) {
    open_with_options(app, path, parent, air, PackLoadOptions::default()).unwrap();
}

fn open_with_options(
    app: &mut App,
    path: &Path,
    parent: Entity,
    air: Handle<Block>,
    options: PackLoadOptions,
) -> Result<(), WorldFileError> {
    app.insert_resource(SqliteWorld::open_with_options(path, parent, air, options).unwrap());
    let WorldFileEvent::Opened(result) = event(app) else {
        panic!("expected open completion");
    };
    result
}

fn save_result(app: &mut App, request: RequestId) -> Result<(), WorldFileError> {
    match event(app) {
        WorldFileEvent::Saved(id, result) if id == request => result,
        other => panic!("unexpected save event: {other:?}"),
    }
}

fn saved(app: &mut App) {
    let mut file = app.world_mut().resource_mut::<SqliteWorld>();
    let world = file.save_world();
    let actors = file.save_actors();
    save_result(app, world).unwrap();
    save_result(app, actors).unwrap();
}

fn load(app: &mut App, pos: ChunkPos) -> Result<Entity, WorldFileError> {
    let request = app.world_mut().resource_mut::<SqliteWorld>().load(pos);
    match event(app) {
        WorldFileEvent::Loaded(id, result) if id == request => result,
        other => panic!("unexpected load event: {other:?}"),
    }
}

fn unload(app: &mut App, pos: ChunkPos) {
    let request = app.world_mut().resource_mut::<SqliteWorld>().unload(pos);
    match event(app) {
        WorldFileEvent::Unloaded(id, result) if id == request => result.unwrap(),
        other => panic!("unexpected unload event: {other:?}"),
    }
}

#[test]
fn existing_world_open_does_not_create_or_initialize_files() {
    let dir = std::env::temp_dir().join(format!("bones-cubed-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("world.sqlite");
    let mut app = application(false);
    let parent = app.world_mut().spawn(BWorld::default()).id();

    assert!(list_world_chunks(&path).is_err());
    assert!(!path.exists());
    for exists in [false, true] {
        if exists {
            std::fs::File::create(&path).unwrap();
        }
        app.insert_resource(
            SqliteWorld::open_existing(
                &path,
                parent,
                Handle::default(),
                PackLoadOptions::default(),
            )
            .unwrap(),
        );
        assert!(matches!(event(&mut app), WorldFileEvent::Opened(Err(_))));
        if exists {
            assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        } else {
            assert!(!path.exists());
        }
    }
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn world_round_trip_with_cross_chunk_fixed_actor() {
    let dir = std::env::temp_dir().join(format!("bones-cubed-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("world.sqlite");
    let copied = dir.join("copy.sqlite");
    let lower = ChunkPos::default();
    let upper = ChunkPos::new(0, 1, 0);
    let anchor = BlockPos::new(1, 15, 2);
    let border = LocalPos::new(1, 0, 2);
    let sample = LocalPos::new(15, 2, 7);

    let mut app = application(true);
    app.register_actor_state::<Legacy>();
    let ecs = app.world_mut();
    let server = ecs.resource::<AssetServer>();
    let air: Handle<Block> = server.load("terrain/blocks/air.block");
    let dirt: Handle<Block> = server.load("terrain/blocks/dirt.block");
    let door = server.load("placement/actors/door.actor");
    let proto = server.load("placement/actors/proto.actor");
    let parent = ecs.spawn(BWorld::default()).id();
    let mut base = BChunk::new(lower, air.clone());
    base.set_block_unchecked(sample, &dirt);
    let lower_chunk = ecs.spawn((ChildOf(parent), base)).id();
    ecs.spawn((ChildOf(parent), BChunk::new(upper, air.clone())));
    let marker = ecs.resource_scope(|ecs, mut types: Mut<FixedActorTypes>| {
        types.register_sized(
            &mut ecs.resource_mut::<Assets<Block>>(),
            door,
            "Door",
            UVec3::new(1, 2, 1),
        )
    });
    let fixed_uuid = ActorUuid::default();
    let fixed = ecs
        .run_system_once_with(
            move |In((parent, marker, air, uuid)): In<(
                Entity,
                Handle<Block>,
                Handle<Block>,
                ActorUuid,
            )>,
                  worlds: Query<&BWorld>,
                  mut chunks: BChunkWriter| {
                chunks.try_place_fixed_actor(
                    worlds.get(parent).unwrap(),
                    anchor,
                    &marker,
                    &air,
                    uuid,
                )
            },
            (parent, marker, air.clone(), fixed_uuid),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        ecs.get::<BChunk>(lower_chunk)
            .unwrap()
            .get_fixed_actor(anchor.local_pos()),
        Some(fixed)
    );

    let moving = ecs
        .spawn((
            ChildOf(parent),
            ActorInstance(proto),
            Transform::from_xyz(3.0, 2.0, 4.0),
        ))
        .id();
    let moving_uuid = *ecs.get::<ActorUuid>(moving).unwrap();
    open(&mut app, &path, parent, air);
    app.world_mut().entity_mut(moving).insert(Legacy(7));
    app.world_mut().get_mut::<Health>(moving).unwrap().0 = 42;
    app.world_mut().get_mut::<Health>(fixed).unwrap().0 = 43;
    saved(&mut app);
    assert_eq!(list_world_chunks(&path).unwrap(), [lower, upper]);

    app.world_mut()
        .get_mut::<Transform>(moving)
        .unwrap()
        .translation
        .y = 17.5;
    saved(&mut app);

    let db = rusqlite::Connection::open(&path).unwrap();
    let count: i64 = db
        .query_row("SELECT count(*) FROM actors", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 2);
    let chunk_y: i64 = db
        .query_row(
            "SELECT chunk_y FROM actors WHERE uuid = ?1",
            [*moving_uuid.0.as_bytes()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(chunk_y, 1);
    db.execute_batch("
        CREATE TRIGGER no_chunk_updates BEFORE UPDATE ON chunks BEGIN SELECT RAISE(ABORT, 'unchanged chunk'); END;
        CREATE TRIGGER no_actor_updates BEFORE UPDATE ON actors BEGIN SELECT RAISE(ABORT, 'unchanged actor'); END;
    ").unwrap();
    saved(&mut app);
    db.execute_batch("DROP TRIGGER no_chunk_updates; DROP TRIGGER no_actor_updates;")
        .unwrap();
    copy_world(&path, &copied).unwrap();
    drop(db);
    drop(app);
    rusqlite::Connection::open(&copied)
        .unwrap()
        .execute(
            "UPDATE actors SET state = json_set(state, '$.unregistered', 25) WHERE uuid = ?1",
            [*moving_uuid.0.as_bytes()],
        )
        .unwrap();

    let mut missing = application(false);
    let parent = missing.world_mut().spawn(BWorld::default()).id();
    let error = open_with_options(
        &mut missing,
        &copied,
        parent,
        Handle::default(),
        PackLoadOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(error, WorldFileError::Manifest(message)
        if message.contains("missing pack \"terrain\"") && message.contains("missing pack \"placement\"")));

    drop(missing);

    let mut app = application(true);
    app.register_actor_state::<Energy>()
        .register_actor_state::<Legacy>()
        .register_actor_variety(
            ActorVariety::new("living")
                .with(Health(100))
                .with_factory(|| Energy(77)),
        );
    let ecs = app.world_mut();
    let air = ecs
        .resource::<AssetServer>()
        .load("terrain/blocks/air.block");
    let parent = ecs.spawn(BWorld::default()).id();
    open(&mut app, &copied, parent, air);
    let base = load(&mut app, lower).unwrap();
    assert!(
        app.world()
            .get::<BChunk>(base)
            .unwrap()
            .get_fixed_actor(anchor.local_pos())
            .is_none()
    );
    let request = app
        .world_mut()
        .resource_mut::<SqliteWorld>()
        .save_chunks([lower]);
    save_result(&mut app, request).unwrap();
    let top = load(&mut app, upper).unwrap();
    let ecs = app.world_mut();
    let base_entity = base;
    let base = ecs.get::<BChunk>(base_entity).unwrap();
    assert_eq!(
        base.get_block(sample).path().unwrap().path().to_str(),
        Some("terrain/blocks/dirt.block")
    );
    let fixed = base.get_fixed_actor(anchor.local_pos()).unwrap();
    assert_eq!(
        ecs.get::<BChunk>(top).unwrap().get_fixed_actor(border),
        Some(fixed)
    );
    assert_eq!(ecs.get::<ActorUuid>(fixed), Some(&fixed_uuid));
    let mut actors = ecs.query::<(&ActorUuid, &Health, &Energy, &Transform)>();
    let (uuid, health, energy, pose) = actors
        .iter(ecs)
        .find(|(uuid, ..)| **uuid == moving_uuid)
        .unwrap();
    assert_eq!(health.0, 42);
    assert_eq!(energy.0, 77);
    assert_eq!(pose.translation, Vec3::new(3.0, 17.5, 4.0));
    let uuid = *uuid;
    let mut actors = ecs.query::<(Entity, &ActorUuid)>();
    let (restored, _) = actors.iter(ecs).find(|(_, id)| **id == uuid).unwrap();
    assert_eq!(ecs.get::<Legacy>(restored).unwrap().0, 7);
    assert_eq!(ecs.get::<Health>(fixed).unwrap().0, 43);
    assert!(ecs.get::<Unsaved>(base_entity).is_none());
    assert!(ecs.get::<Unsaved>(top).is_none());
    assert!(ecs.get::<Unsaved>(fixed).is_none());
    assert!(ecs.get::<Unsaved>(restored).is_none());
    ecs.get_mut::<Energy>(restored).unwrap().0 = 78;
    saved(&mut app);

    let db = rusqlite::Connection::open(&copied).unwrap();
    let read_state = || {
        let state: String = db
            .query_row(
                "SELECT state FROM actors WHERE uuid = ?1",
                [*moving_uuid.0.as_bytes()],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str::<serde_json::Value>(&state).unwrap()
    };
    assert_eq!(
        read_state(),
        serde_json::json!({"health": 42, "legacy": 7, "energy": 78, "unregistered": 25})
    );
    app.world_mut().entity_mut(restored).remove::<Legacy>();
    saved(&mut app);
    assert_eq!(
        read_state(),
        serde_json::json!({"health": 42, "energy": 78, "unregistered": 25})
    );
    db.execute_batch(
        "CREATE TRIGGER fail_actor_update BEFORE UPDATE ON actors
        BEGIN SELECT RAISE(ABORT, 'save failed'); END;",
    )
    .unwrap();
    app.world_mut().get_mut::<Health>(restored).unwrap().0 = 12;
    let request = app.world_mut().resource_mut::<SqliteWorld>().save_actors();
    assert!(save_result(&mut app, request).is_err());
    assert!(app.world().get::<Unsaved>(restored).is_some());
    db.execute_batch("DROP TRIGGER fail_actor_update;").unwrap();
    saved(&mut app);
    assert!(app.world().get::<Unsaved>(restored).is_none());

    assert!(
        matches!(load(&mut app, upper), Err(WorldFileError::AlreadyLoaded(pos)) if pos == upper)
    );
    app.world_mut().get_mut::<Health>(fixed).unwrap().0 = 88;
    app.world_mut().get_mut::<Health>(restored).unwrap().0 = 89;
    unload(&mut app, upper);
    assert!(app.world().get_entity(top).is_err());
    assert!(app.world().get_entity(restored).is_err());
    assert!(app.world().get_entity(fixed).is_err());
    assert!(
        app.world()
            .get::<BChunk>(base_entity)
            .unwrap()
            .get_fixed_actor(anchor.local_pos())
            .is_none()
    );
    let reloaded_top = load(&mut app, upper).unwrap();
    let ecs = app.world_mut();
    let fixed = ecs
        .get::<BChunk>(reloaded_top)
        .unwrap()
        .get_fixed_actor(border)
        .unwrap();
    assert_eq!(ecs.get::<ActorUuid>(fixed), Some(&fixed_uuid));
    assert_eq!(ecs.get::<Health>(fixed).unwrap().0, 43);
    let mut actors = ecs.query_filtered::<(Entity, &ActorUuid), With<ActorInstance>>();
    let live: Vec<_> = actors
        .iter(ecs)
        .map(|(entity, uuid)| (entity, *uuid))
        .collect();
    assert_eq!(live.len(), 2);
    let restored = live
        .iter()
        .find(|(_, uuid)| *uuid == moving_uuid)
        .unwrap()
        .0;
    assert_eq!(ecs.get::<Health>(restored).unwrap().0, 12);
    saved(&mut app);

    app.world_mut().despawn(restored);
    let start = Instant::now();
    loop {
        app.update();
        let count: i64 = db
            .query_row("SELECT count(*) FROM actors", [], |row| row.get(0))
            .unwrap();
        if count == 1 {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "despawned actor row was not deleted"
        );
        thread::sleep(Duration::from_millis(2));
    }
    drop(db);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[derive(Clone, Default)]
struct LogCapture(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for LogCapture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn capture_warnings() -> (LogCapture, tracing::subscriber::DefaultGuard) {
    let capture = LogCapture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    (capture, tracing::subscriber::set_default(subscriber))
}

#[test]
fn directly_despawning_a_chunk_warns_about_deleted_actors() {
    let dir = std::env::temp_dir().join(format!("bones-cubed-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("world.sqlite");
    let mut app = application(true);
    let ecs = app.world_mut();
    let server = ecs.resource::<AssetServer>();
    let air = server.load("terrain/blocks/air.block");
    let proto = server.load("placement/actors/proto.actor");
    let pos = ChunkPos::new(1, 2, 3);
    let world = ecs.spawn(BWorld::default()).id();
    let chunk = ecs
        .spawn((ChildOf(world), BChunk::new(pos, air.clone())))
        .id();
    ecs.spawn((ChildOf(chunk), ActorInstance(proto)));
    open(&mut app, &path, world, air);
    saved(&mut app);

    let (capture, _logs) = capture_warnings();
    app.world_mut().despawn(chunk);
    let bytes = capture.0.lock().unwrap();
    let messages = String::from_utf8_lossy(&bytes);
    assert!(
        messages.contains(&format!(
            "SQLite chunk {pos} despawned without SqliteWorld::unload. This will delete 1 actor(s)."
        )),
        "{messages}"
    );

    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn chunk_writer_marks_only_real_edits_unsaved() {
    let dir = std::env::temp_dir().join(format!("bones-cubed-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("world.sqlite");
    let mut app = application(true);
    let ecs = app.world_mut();
    let server = ecs.resource::<AssetServer>();
    let air = server.load("terrain/blocks/air.block");
    let dirt = server.load("terrain/blocks/dirt.block");
    let world = ecs.spawn(BWorld::default()).id();
    let chunk = ecs
        .spawn((
            ChildOf(world),
            BChunk::new(ChunkPos::default(), air.clone()),
        ))
        .id();
    open(&mut app, &path, world, air.clone());
    saved(&mut app);

    let pos = LocalPos::new(0, 0, 0);
    app.world_mut()
        .run_system_once(move |mut chunks: BChunkWriter| {
            let reader = chunks.chunk_mut(chunk).unwrap();
            assert_eq!(reader.get_block(pos), &air);
            assert!(reader.get_fixed_actor(pos).is_none());
        })
        .unwrap();
    app.update();
    assert!(app.world().get::<Unsaved>(chunk).is_none());

    app.world_mut()
        .run_system_once(move |mut chunks: BChunkWriter| {
            let mut writer = chunks.chunk_mut(chunk).unwrap();
            let block = writer.get_block(pos).clone();
            writer.set_block(pos, &block);
        })
        .unwrap();
    app.update();
    assert!(app.world().get::<Unsaved>(chunk).is_none());

    app.world_mut()
        .run_system_once(move |mut chunks: BChunkWriter| {
            chunks.chunk_mut(chunk).unwrap().set_block(pos, &dirt);
        })
        .unwrap();
    app.update();
    assert!(app.world().get::<Unsaved>(chunk).is_some());

    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

fn advance(app: &mut App, millis: u64) {
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        millis,
    )));
    app.update();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
}

fn autosaved(app: &mut App) {
    match event(app) {
        WorldFileEvent::Saved(_, result) => result.unwrap(),
        other => panic!("unexpected auto-save event: {other:?}"),
    }
}

#[test]
fn auto_save_debounces_bounds_batches_and_flushes_on_unload() {
    let dir = std::env::temp_dir().join(format!("bones-cubed-autosave-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("world.sqlite");
    let mut app = application(true);
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    let ecs = app.world_mut();
    let server = ecs.resource::<AssetServer>();
    let air: Handle<Block> = server.load("terrain/blocks/air.block");
    let dirt: Handle<Block> = server.load("terrain/blocks/dirt.block");
    let proto = server.load("placement/actors/proto.actor");
    let world = ecs.spawn(BWorld::default()).id();
    open(&mut app, &path, world, air.clone());
    let pos = ChunkPos::default();
    let chunk = app
        .world_mut()
        .spawn((ChildOf(world), BChunk::new(pos, air.clone())))
        .id();
    let actor = app
        .world_mut()
        .spawn((ChildOf(world), ActorInstance(proto)))
        .id();
    advance(&mut app, 0);
    let db = rusqlite::Connection::open(&path).unwrap();
    let count = || {
        db.query_row("SELECT count(*) FROM chunks", [], |row| {
            row.get::<_, u32>(0)
        })
        .unwrap()
    };
    assert_eq!(count(), 0);

    app.world_mut()
        .resource_mut::<SqliteWorld>()
        .set_auto_save(Some(AutoSave {
            delay: Duration::from_millis(200),
            max_delay: Duration::from_millis(500),
            max_batch_size: NonZeroUsize::new(1).unwrap(),
        }));
    advance(&mut app, 100);
    assert!(app.world().get::<Unsaved>(chunk).is_some());
    assert!(app.world().get::<Unsaved>(actor).is_some());
    advance(&mut app, 100);
    assert_ne!(
        app.world().get::<Unsaved>(chunk).is_some(),
        app.world().get::<Unsaved>(actor).is_some(),
        "one entity should be selected in the first batch",
    );
    autosaved(&mut app);
    autosaved(&mut app);
    assert_eq!(count(), 1);

    let cell = LocalPos::new(1, 1, 1);
    let edit_block = |app: &mut App, block: &Handle<Block>| {
        let block = block.clone();
        app.world_mut()
            .run_system_once(move |mut chunks: BChunkWriter| {
                chunks.chunk_mut(chunk).unwrap().set_block(cell, &block);
            })
            .unwrap();
    };
    edit_block(&mut app, &dirt);
    advance(&mut app, 0);
    advance(&mut app, 100);
    edit_block(&mut app, &air);
    advance(&mut app, 0);
    advance(&mut app, 100);
    assert!(app.world().get::<Unsaved>(chunk).is_some());
    advance(&mut app, 100);
    assert!(app.world().get::<Unsaved>(chunk).is_none());
    autosaved(&mut app);

    app.world_mut().get_mut::<Health>(actor).unwrap().0 = 1;
    advance(&mut app, 0);
    for value in 2 ..= 6 {
        app.world_mut().get_mut::<Health>(actor).unwrap().0 = value;
        advance(&mut app, 100);
        assert_eq!(app.world().get::<Unsaved>(actor).is_some(), value < 6);
    }
    autosaved(&mut app);

    edit_block(&mut app, &dirt);
    app.world_mut().get_mut::<Health>(actor).unwrap().0 = 55;
    unload(&mut app, pos);
    let reloaded = load(&mut app, pos).unwrap();
    let ecs = app.world_mut();
    assert_eq!(ecs.get::<BChunk>(reloaded).unwrap().get_block(cell), &dirt);
    let mut actors = ecs.query_filtered::<&Health, With<ActorInstance>>();
    assert_eq!(actors.single(ecs).unwrap().0, 55);
    drop(db);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unload_save_allows_other_chunks_to_continue_and_orders_its_reload() {
    let dir = std::env::temp_dir().join(format!("bones-cubed-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("world.sqlite");
    let mut app = application(true);
    let ecs = app.world_mut();
    let server = ecs.resource::<AssetServer>();
    let air = server.load("terrain/blocks/air.block");
    let dirt = server.load("terrain/blocks/dirt.block");
    let proto = server.load("placement/actors/proto.actor");
    let world = ecs.spawn(BWorld::default()).id();
    let [a, b, c] = [
        ChunkPos::default(),
        ChunkPos::new(1, 0, 0),
        ChunkPos::new(2, 0, 0),
    ];
    let [chunk_a, _, chunk_c] = [a, b, c].map(|pos| {
        ecs.spawn((ChildOf(world), BChunk::new(pos, air.clone())))
            .id()
    });
    let actor = ecs.spawn((ChildOf(world), ActorInstance(proto))).id();
    let uuid = *ecs.get::<ActorUuid>(actor).unwrap();
    open(&mut app, &path, world, air);
    saved(&mut app);
    unload(&mut app, b);
    app.world_mut()
        .resource_mut::<SqliteWorld>()
        .set_auto_save(Some(AutoSave {
            delay: Duration::from_secs(60),
            max_delay: Duration::from_secs(60),
            max_batch_size: NonZeroUsize::new(1).unwrap(),
        }));

    // A reserved write lock lets WAL readers continue, but prevents the
    // unload from committing until the test releases it.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    app.world_mut().get_mut::<Health>(actor).unwrap().0 = 55;
    app.world_mut()
        .run_system_once(move |mut chunks: BChunkWriter| {
            chunks
                .chunk_mut(chunk_c)
                .unwrap()
                .set_block(LocalPos::new(0, 0, 0), &dirt);
        })
        .unwrap();
    let (unload_a, load_a, load_b, save_c) = {
        let mut file = app.world_mut().resource_mut::<SqliteWorld>();
        (
            file.unload(a),
            file.load(a),
            file.load(b),
            file.save_chunks([c]),
        )
    };
    let first = event(&mut app);
    assert!(
        matches!(first, WorldFileEvent::Loaded(id, Ok(_)) if id == load_b),
        "{first:?}"
    );
    assert!(app.world().get_entity(chunk_a).is_ok());
    assert!(app.world().get_entity(actor).is_ok());
    assert!(app.world().get::<Unsaved>(chunk_c).is_none());

    db.execute_batch("COMMIT").unwrap();
    let mut unloaded = false;
    let mut loaded = false;
    let mut saved = false;
    while !loaded || !saved {
        match event(&mut app) {
            WorldFileEvent::Unloaded(id, Ok(())) if id == unload_a => unloaded = true,
            WorldFileEvent::Loaded(id, Ok(entity)) if id == load_a => {
                assert!(unloaded);
                assert_ne!(entity, chunk_a);
                loaded = true;
            }
            WorldFileEvent::Saved(id, Ok(())) if id == save_c => saved = true,
            other => panic!("unexpected completion: {other:?}"),
        }
    }
    let ecs = app.world_mut();
    assert!(ecs.get_entity(actor).is_err());
    let mut restored = ecs.query::<(&ActorUuid, &Health)>();
    let (restored_uuid, health) = restored.single(ecs).unwrap();
    assert_eq!(*restored_uuid, uuid);
    assert_eq!(health.0, 55);

    drop(db);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

fn open_manifest(
    path: &Path,
    terrain_version: &str,
    omit_content: bool,
    options: PackLoadOptions,
) -> Result<App, WorldFileError> {
    let mut app = application_with_packs(true, terrain_version, omit_content);
    let ecs = app.world_mut();
    let air = ecs
        .resource::<AssetServer>()
        .load("terrain/blocks/air.block");
    let parent = ecs.spawn(BWorld::default()).id();
    open_with_options(&mut app, path, parent, air, options)?;
    Ok(app)
}

#[test]
fn sqlite_manifest_uses_pack_versions_and_safe_or_forced_content() {
    let (capture, _logs) = capture_warnings();

    let dir = std::env::temp_dir().join(format!("bones-cubed-manifest-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("world.sqlite");
    let mut app = application(true);
    let ecs = app.world_mut();
    let server = ecs.resource::<AssetServer>();
    let air = server.load("terrain/blocks/air.block");
    let dirt = server.load("terrain/blocks/dirt.block");
    let proto = server.load("placement/actors/proto.actor");
    let world = ecs.spawn(BWorld::default()).id();
    let pos = ChunkPos::default();
    let cell = LocalPos::new(2, 3, 4);
    let mut chunk = BChunk::new(pos, air.clone());
    chunk.set_block_unchecked(cell, &dirt);
    ecs.spawn((ChildOf(world), chunk));
    ecs.spawn((ChildOf(world), ActorInstance(proto)));
    open(&mut app, &path, world, air);
    saved(&mut app);
    drop(app);

    let legacy_path = dir.join("legacy.sqlite");
    copy_world(&path, &legacy_path).unwrap();
    let legacy = rusqlite::Connection::open(&legacy_path).unwrap();
    legacy
        .execute_batch(
            "DROP TABLE content_manifest;
         DROP TABLE pack_manifest;
         ALTER TABLE meta ADD COLUMN required_packs TEXT NOT NULL DEFAULT '[]';
         UPDATE meta SET format_version = 1, required_packs = '[\"terrain\",\"placement\"]';
         PRAGMA user_version = 1;",
        )
        .unwrap();
    assert_eq!(list_world_chunks(&legacy_path).unwrap(), [pos]);
    assert_eq!(
        legacy
            .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
            .unwrap(),
        1
    );
    let mut migrated =
        open_manifest(&legacy_path, "1.0.0", false, PackLoadOptions::default()).unwrap();
    load(&mut migrated, pos).unwrap();
    let migrated_version: i64 = legacy
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(migrated_version, 2);
    let previous_version: Option<String> = legacy
        .query_row(
            "SELECT version FROM pack_manifest WHERE name = 'terrain'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(previous_version, None);
    let save = migrated
        .world_mut()
        .resource_mut::<SqliteWorld>()
        .save_chunks([pos]);
    save_result(&mut migrated, save).unwrap();
    let new_version: String = legacy
        .query_row(
            "SELECT version FROM pack_manifest WHERE name = 'terrain'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(new_version, "1.0.0");
    drop(legacy);
    drop(migrated);

    let db = rusqlite::Connection::open(&path).unwrap();
    let terrain_version = || {
        db.query_row(
            "SELECT version FROM pack_manifest WHERE name = 'terrain'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap()
    };
    let has_content = |id: &str| {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM content_manifest WHERE content_id = ?1)",
            [id],
            |row| row.get::<_, bool>(0),
        )
        .unwrap()
    };
    assert_eq!(terrain_version(), "1.0.0");
    assert!(has_content("<block:terrain:grass>"));
    assert!(has_content("<actor:placement:sign>"));

    let mut early = application(false);
    let ecs = early.world_mut();
    let server = ecs.resource::<AssetServer>();
    let terrain = server.load::<Pack>("terrain/terrain.pack");
    let placement = server.load::<Pack>("placement/placement.pack");
    let air = server.load("terrain/blocks/air.block");
    let parent = ecs.spawn(BWorld::default()).id();
    open_with_options(
        &mut early,
        &path,
        parent,
        air,
        PackLoadOptions::default()
            .with_pack(terrain)
            .with_pack(placement),
    )
    .unwrap();
    drop(early);

    let force = || PackLoadOptions::default().with_default_mode(PackLoadMode::Force);
    for (available, recorded) in [("2.0.0", "1.0.0"), ("1.0.0", "1.1.0")] {
        db.execute(
            "UPDATE pack_manifest SET version = ?1 WHERE name = 'terrain'",
            [recorded],
        )
        .unwrap();
        let result = open_manifest(&path, available, false, PackLoadOptions::default());
        assert!(matches!(result, Err(WorldFileError::Manifest(ref message))
            if message.contains("incompatible version") && message.contains(available)
                && message.contains(recorded)));
        assert!(open_manifest(&path, available, false, force()).is_ok());
    }
    db.execute(
        "UPDATE pack_manifest SET version = '1.0.0' WHERE name = 'terrain'",
        [],
    )
    .unwrap();
    for available in ["1.0.1", "1.1.0"] {
        assert!(open_manifest(&path, available, false, PackLoadOptions::default()).is_ok());
    }

    db.execute("INSERT INTO pack_manifest VALUES ('absent', '1.0.0')", [])
        .unwrap();
    let result = open_manifest(&path, "2.0.0", true, PackLoadOptions::default());
    assert!(matches!(result, Err(WorldFileError::Manifest(ref message))
        if message.contains("missing pack \"absent\"")
            && message.contains("incompatible version 2.0.0")
            && message.contains("missing block <block:terrain:dirt>")
            && message.contains("missing actor <actor:placement:proto>")));
    assert!(open_manifest(&path, "2.0.0", true, force()).is_ok());

    let mixed = || {
        PackLoadOptions::default()
            .with_mode("terrain", PackLoadMode::Force)
            .with_mode("absent", PackLoadMode::Force)
    };
    let result = open_manifest(&path, "2.0.0", true, mixed());
    assert!(matches!(result, Err(WorldFileError::Manifest(ref message))
        if message.contains("missing actor <actor:placement:proto>")
            && !message.contains("terrain") && !message.contains("absent")));
    let options = mixed().with_mode("placement", PackLoadMode::Force);
    let mut app = open_manifest(&path, "1.1.0", true, options).unwrap();
    let chunk = load(&mut app, pos).unwrap();
    let block = app.world().get::<BChunk>(chunk).unwrap().get_block(cell);
    assert_eq!(
        block.path().unwrap().path(),
        Path::new("terrain/blocks/air.block")
    );
    let count: u32 = db
        .query_row("SELECT count(*) FROM actors", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
    assert_eq!(
        app.world_mut()
            .query::<&ActorInstance>()
            .iter(app.world())
            .count(),
        0
    );

    let ecs = app.world_mut();
    let grass = ecs
        .resource::<AssetServer>()
        .load("terrain/blocks/grass.block");
    ecs.run_system_once(move |mut chunks: BChunkWriter| {
        chunks.chunk_mut(chunk).unwrap().set_block(cell, &grass);
    })
    .unwrap();
    saved(&mut app);
    assert_eq!(terrain_version(), "1.1.0");
    assert!(has_content("<block:terrain:dirt>"));
    assert!(has_content("<actor:placement:proto>"));

    assert!(open_manifest(&path, "1.0.0", false, force()).is_ok());
    let logs = capture.0.lock().unwrap();
    let logs = std::str::from_utf8(&logs).unwrap();
    for message in [
        "missing pack \"absent\"",
        "incompatible version 2.0.0",
        "incompatible version 1.0.0, required 1.1.0",
        "missing block <block:terrain:dirt>",
        "missing actor <actor:placement:proto>",
        "Replaced missing block <block:terrain:dirt> with air",
        "Deleted missing actor <actor:placement:proto>",
    ] {
        assert!(logs.contains(message), "missing log {message:?} in {logs}");
    }
    drop(db);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}
