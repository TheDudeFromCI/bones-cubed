#![cfg(feature = "sqlite")]
//! World settings, chunk creation, generators and world bounds.

#[path = "support/legacy_sqlite.rs"]
mod legacy_sqlite;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use bevy::asset::AssetPlugin;
use bevy::asset::io::memory::{Dir, MemoryAssetReader};
use bevy::asset::io::{
    AssetReader,
    AssetReaderError,
    AssetSourceBuilder,
    AssetSourceId,
    PathStream,
    Reader,
};
#[cfg(feature = "render")]
use bevy::image::{CompressedImageFormats, ImageLoader, ImagePlugin};
#[cfg(feature = "render")]
use bevy::mesh::MeshPlugin;
#[cfg(feature = "render")]
use bevy::picking::backend::{PointerHits, ray::RayMap};
use bevy::prelude::*;
use bones_cubed::BonesCubedPlugin;
use bones_cubed::block::asset::Block;
use bones_cubed::sqlite::{
    AutoSave,
    PackLoadOptions,
    RequestId,
    SqliteWorld,
    SqliteWorldPlugin,
    Unsaved,
    WorldFileError,
    WorldFileEvent,
    keys,
};
use bones_cubed::world::bounds::WorldBounds;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::generator::{FlatGenerator, WorldGenerator};
use bones_cubed::world::pack::{ContentRegistry, Pack};
use bones_cubed::world::pos::{ChunkPos, LocalPos};
use bones_cubed::world::world::BWorld;

#[derive(Resource)]
struct Packs(#[allow(dead_code)] Handle<Pack>);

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

/// Holds back reads of `.pack` files until the gate opens, so a test can
/// open a world while its pack is still loading.
struct GatedReader {
    inner: MemoryAssetReader,
    open: Arc<AtomicBool>,
}

impl AssetReader for GatedReader {
    async fn read<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        while path.extension().is_some_and(|ext| ext == "pack")
            && !self.open.load(Ordering::Acquire)
        {
            thread::sleep(Duration::from_millis(1));
            bevy::tasks::futures_lite::future::yield_now().await;
        }
        self.inner.read(path).await
    }

    async fn read_meta<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        self.inner.read_meta(path).await
    }

    async fn read_directory<'a>(
        &'a self,
        path: &'a Path,
    ) -> Result<Box<PathStream>, AssetReaderError> {
        self.inner.read_directory(path).await
    }

    async fn is_directory<'a>(&'a self, path: &'a Path) -> Result<bool, AssetReaderError> {
        self.inner.is_directory(path).await
    }
}

/// Opens the gate of the `packs://` source.
#[derive(Resource)]
struct PackGate(Arc<AtomicBool>);

/// An app with the terrain pack in memory, on the default source or on a
/// `packs://` source. With `wait`, the pack has loaded when this returns.
/// Without it, `packs://` holds the pack back until [`PackGate`] opens.
fn application(on_packs_source: bool, wait: bool) -> App {
    let root = Dir::default();
    insert_asset_directory(&root, Path::new("assets/terrain"));
    let empty = Dir::default();
    let (default, packs) = if on_packs_source {
        (empty, root)
    } else {
        (root, empty)
    };
    let gate = Arc::new(AtomicBool::new(wait));
    let mut app = App::new();
    app.register_asset_source(
        AssetSourceId::Default,
        AssetSourceBuilder::new(move || {
            Box::new(MemoryAssetReader {
                root: default.clone(),
            })
        }),
    )
    .register_asset_source("packs", {
        let gate = Arc::clone(&gate);
        AssetSourceBuilder::new(move || {
            Box::new(GatedReader {
                inner: MemoryAssetReader {
                    root: packs.clone(),
                },
                open: Arc::clone(&gate),
            })
        })
    });
    app.insert_resource(PackGate(gate));
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        #[cfg(feature = "render")]
        ImagePlugin::default(),
        #[cfg(feature = "render")]
        MeshPlugin,
        // Gizmo systems need it. The editor turns the feature on in
        // workspace builds.
        #[cfg(feature = "gizmos")]
        bevy::gizmos::GizmoPlugin,
        BonesCubedPlugin,
        SqliteWorldPlugin,
    ));
    #[cfg(feature = "render")]
    app.init_asset::<StandardMaterial>()
        .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
        .init_resource::<RayMap>()
        .add_message::<PointerHits>();
    let path = if on_packs_source {
        "packs://terrain/terrain.pack"
    } else {
        "terrain/terrain.pack"
    };
    let pack: Handle<Pack> = app.world().resource::<AssetServer>().load(path);
    app.insert_resource(Packs(pack.clone()));
    if wait {
        let start = Instant::now();
        while !app
            .world()
            .resource::<AssetServer>()
            .is_loaded_with_dependencies(pack.id())
            || !app
                .world()
                .resource::<ContentRegistry>()
                .contains_pack("terrain")
        {
            app.update();
            assert!(start.elapsed() < Duration::from_secs(10), "pack timed out");
            thread::sleep(Duration::from_millis(2));
        }
    }
    app
}

fn block(app: &App, name: &str) -> Handle<Block> {
    app.world()
        .resource::<AssetServer>()
        .load(format!("terrain/blocks/{name}.block"))
}

fn temp_world(prefix: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("bones-cubed-{prefix}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("world.sqlite");
    (dir, path)
}

fn file_mut(app: &mut App, world: Entity) -> Mut<'_, SqliteWorld> {
    app.world_mut().get_mut::<SqliteWorld>(world).unwrap()
}

fn file(app: &App, world: Entity) -> &SqliteWorld {
    app.world().get::<SqliteWorld>(world).unwrap()
}

fn event(app: &mut App, world: Entity) -> WorldFileEvent {
    let start = Instant::now();
    loop {
        app.update();
        if let Some(event) = file_mut(app, world).poll() {
            return event;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "no world-file event"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

/// Spawns a world and opens the file on it.
fn open(
    app: &mut App,
    path: &Path,
    options: PackLoadOptions,
) -> (Entity, Result<(), WorldFileError>) {
    let file = SqliteWorld::open_with_options(path, options).unwrap();
    let world = app.world_mut().spawn((BWorld::default(), file)).id();
    let WorldFileEvent::Opened(result) = event(app, world) else {
        panic!("expected open completion");
    };
    (world, result)
}

fn open_ok(app: &mut App, path: &Path) -> Entity {
    let (world, result) = open(app, path, PackLoadOptions::default());
    result.unwrap();
    world
}

fn close(app: &mut App, world: Entity) {
    let id = file_mut(app, world).close();
    loop {
        match event(app, world) {
            WorldFileEvent::Closed(closed, result) if closed == id => break result.unwrap(),
            // Auto-saves report their own results.
            WorldFileEvent::Saved(_, result) => result.unwrap(),
            other => panic!("unexpected close event: {other:?}"),
        }
    }
    app.world_mut().despawn(world);
}

fn save(app: &mut App, world: Entity) {
    let id = file_mut(app, world).save_world();
    match event(app, world) {
        WorldFileEvent::Saved(saved, result) if saved == id => result.unwrap(),
        other => panic!("unexpected save event: {other:?}"),
    }
}

fn loaded(app: &mut App, world: Entity, id: RequestId) -> Result<Entity, WorldFileError> {
    match event(app, world) {
        WorldFileEvent::Loaded(loaded, result) if loaded == id => result,
        other => panic!("unexpected load event: {other:?}"),
    }
}

fn request(app: &mut App, world: Entity, pos: ChunkPos) -> Result<Entity, WorldFileError> {
    let id = file_mut(app, world).request_chunk(pos);
    loaded(app, world, id)
}

fn unload(app: &mut App, world: Entity, pos: ChunkPos) {
    let id = file_mut(app, world).unload(pos);
    match event(app, world) {
        WorldFileEvent::Unloaded(unloaded, result) if unloaded == id => result.unwrap(),
        other => panic!("unexpected unload event: {other:?}"),
    }
}

fn flat(app: &App, name: &str, height: u32) -> Arc<dyn WorldGenerator> {
    let registry = app.world().resource::<ContentRegistry>();
    Arc::new(FlatGenerator::new(registry, block(app, name), height).unwrap())
}

fn chunk_block(app: &App, chunk: Entity, pos: LocalPos) -> Handle<Block> {
    app.world()
        .get::<BChunk>(chunk)
        .unwrap()
        .get_block(pos)
        .clone()
}

fn db_settings(path: &Path) -> Vec<(String, String)> {
    let db = rusqlite::Connection::open(path).unwrap();
    let mut statement = db
        .prepare("SELECT key, value FROM world_settings ORDER BY key")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn settings_round_trip_and_keep_keys_of_other_apps() {
    let (dir, path) = temp_world("settings");
    let mut app = application(false, true);
    let world = open_ok(&mut app, &path);
    let generator = flat(&app, "grass", 3);
    let mut world_file = file_mut(&mut app, world);
    world_file.set_setting("awgen.spawn", "(1, 2, 3)").unwrap();
    world_file.set_setting("awgen.removed", "x").unwrap();
    world_file.set_chunks_locked(true).unwrap();
    world_file
        .set_bounds(Some(WorldBounds::from_radius(2)))
        .unwrap();
    world_file.set_generator(Some(generator)).unwrap();
    assert_eq!(world_file.setting("awgen.spawn"), Some("(1, 2, 3)"));
    // Changes stay in memory until the next save.
    assert!(db_settings(&path).is_empty());
    save(&mut app, world);
    file_mut(&mut app, world)
        .remove_setting("awgen.removed")
        .unwrap();
    save(&mut app, world);
    close(&mut app, world);

    let rows = db_settings(&path);
    let expected = [
        ("awgen.spawn", "(1, 2, 3)"),
        (keys::GENERATOR, "flat"),
        ("bones3.generator.block", "<block:terrain:grass>"),
        ("bones3.generator.height", "3"),
        (keys::LOCK_CHUNKS, "true"),
        (keys::MAX_WORLD_SIZE, "(-2,-2,-2,2,2,2)"),
    ];
    let expected: Vec<_> = expected
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    assert_eq!(rows, expected);

    // Another app's key, written directly, survives Bones³ saves.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute(
        "INSERT INTO world_settings VALUES ('other.app', 'kept')",
        [],
    )
    .unwrap();
    drop(db);

    let world = open_ok(&mut app, &path);
    let world_file = file(&app, world);
    assert_eq!(world_file.setting("other.app"), Some("kept"));
    assert_eq!(world_file.setting("awgen.removed"), None);
    assert!(world_file.chunks_locked());
    assert_eq!(world_file.bounds(), Some(WorldBounds::from_radius(2)));
    let generator = world_file.generator().unwrap();
    assert_eq!(generator.kind(), "flat");
    assert_eq!(generator.parameters()["height"], "3");
    file_mut(&mut app, world)
        .set_setting("awgen.spawn", "(0, 0, 0)")
        .unwrap();
    save(&mut app, world);
    close(&mut app, world);
    let rows = db_settings(&path);
    assert!(rows.contains(&("other.app".into(), "kept".into())));
    assert!(rows.contains(&("awgen.spawn".into(), "(0, 0, 0)".into())));

    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn set_setting_checks_bones3_keys() {
    let (dir, path) = temp_world("set-setting");
    let mut app = application(false, true);
    // Settings cannot change before the world opens.
    let world = app
        .world_mut()
        .spawn((BWorld::default(), SqliteWorld::open(&path).unwrap()))
        .id();
    assert!(matches!(
        file_mut(&mut app, world).set_setting("awgen.key", "value"),
        Err(WorldFileError::NotOpen)
    ));
    let WorldFileEvent::Opened(result) = event(&mut app, world) else {
        panic!("expected open completion");
    };
    result.unwrap();
    let mut world_file = file_mut(&mut app, world);
    for (key, value) in [
        (keys::LOCK_CHUNKS, "yes"),
        (keys::MAX_WORLD_SIZE, "(1,2)"),
        (keys::MAX_WORLD_SIZE, "-1"),
        (keys::GENERATOR, "flat"),
        ("bones3.generator.height", "2"),
        ("bones3.unknown", "1"),
    ] {
        let result = world_file.set_setting(key, value);
        assert!(
            matches!(&result, Err(WorldFileError::Setting { key: k, .. }) if k == key),
            "{key} = {value}: {result:?}"
        );
    }
    assert!(!world_file.chunks_locked());
    assert_eq!(world_file.bounds(), None);
    assert_eq!(world_file.settings().count(), 0);

    world_file.set_setting(keys::MAX_WORLD_SIZE, " 3 ").unwrap();
    assert_eq!(world_file.bounds(), Some(WorldBounds::from_radius(3)));
    world_file
        .set_setting(keys::MAX_WORLD_SIZE, "null")
        .unwrap();
    assert_eq!(world_file.bounds(), None);
    world_file.set_setting(keys::LOCK_CHUNKS, "true").unwrap();
    world_file.remove_setting(keys::LOCK_CHUNKS).unwrap();
    assert!(!world_file.chunks_locked());
    close(&mut app, world);

    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_settings_fail_to_open() {
    let (dir, path) = temp_world("invalid-settings");
    let mut app = application(false, true);
    let world = open_ok(&mut app, &path);
    close(&mut app, world);

    for (key, value) in [
        (keys::LOCK_CHUNKS, "1"),
        (keys::MAX_WORLD_SIZE, "(1,2,3,4)"),
        (keys::MAX_WORLD_SIZE, "(0,-2,0)"),
        (keys::GENERATOR, "mountains"),
        ("bones3.generator.height", "2"),
    ] {
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute("DELETE FROM world_settings", []).unwrap();
        db.execute("INSERT INTO world_settings VALUES (?1, ?2)", [key, value])
            .unwrap();
        drop(db);
        let (world, result) = open(&mut app, &path, PackLoadOptions::default());
        assert!(
            matches!(&result, Err(WorldFileError::Setting { .. })),
            "{key} = {value}: {result:?}"
        );
        close(&mut app, world);
    }

    // A flat generator with a bad parameter fails too.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "DELETE FROM world_settings;
         INSERT INTO world_settings VALUES ('bones3.generator', 'flat');
         INSERT INTO world_settings VALUES ('bones3.generator.block', '<block:terrain:nothing>');
         INSERT INTO world_settings VALUES ('bones3.generator.height', '1');",
    )
    .unwrap();
    drop(db);
    let (world, result) = open(&mut app, &path, PackLoadOptions::default());
    assert!(
        matches!(result, Err(WorldFileError::Setting { .. })),
        "{result:?}"
    );
    close(&mut app, world);

    // Unknown keys under bones3. are kept with a warning.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "DELETE FROM world_settings;
         INSERT INTO world_settings VALUES ('bones3.from-the-future', 'x');",
    )
    .unwrap();
    drop(db);
    let world = open_ok(&mut app, &path);
    assert_eq!(
        file(&app, world).setting("bones3.from-the-future"),
        Some("x")
    );
    close(&mut app, world);

    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn request_chunk_generates_missing_chunks() {
    let (dir, path) = temp_world("generate");
    let mut app = application(false, true);
    let world = open_ok(&mut app, &path);
    let (grass, air) = (block(&app, "grass"), block(&app, "air"));

    // Without a generator, new chunks are the world's air.
    let empty = request(&mut app, world, ChunkPos::new(5, 0, 5)).unwrap();
    let builtin_air = app
        .world()
        .resource::<bones_cubed::world::builtin::BuiltinContent>()
        .air()
        .clone();
    assert_eq!(
        chunk_block(&app, empty, LocalPos::new(0, 0, 0)),
        builtin_air
    );

    let generator = flat(&app, "grass", 3);
    file_mut(&mut app, world)
        .set_generator(Some(generator))
        .unwrap();
    let floor = request(&mut app, world, ChunkPos::new(0, 0, 0)).unwrap();
    for y in 0 .. 16 {
        let expected = if y < 3 { &grass } else { &builtin_air };
        assert_eq!(
            &chunk_block(&app, floor, LocalPos::new(7, y, 9)),
            expected,
            "y = {y}"
        );
    }
    let below = request(&mut app, world, ChunkPos::new(0, -1, 0)).unwrap();
    assert!(
        app.world()
            .get::<BChunk>(below)
            .unwrap()
            .blocks()
            .all(|(_, block)| *block == builtin_air)
    );
    assert_ne!(air, grass);

    // A new chunk is a child of the world, unsaved, and not in the file yet.
    assert_eq!(app.world().get::<ChildOf>(floor).unwrap().parent(), world);
    assert!(app.world().get::<Unsaved>(floor).is_some());
    assert!(!file(&app, world).contains_chunk(ChunkPos::new(0, 0, 0)));
    // Asking again returns the loaded chunk.
    assert_eq!(
        request(&mut app, world, ChunkPos::new(0, 0, 0)).unwrap(),
        floor
    );

    save(&mut app, world);
    for pos in [
        ChunkPos::new(0, 0, 0),
        ChunkPos::new(0, -1, 0),
        ChunkPos::new(5, 0, 5),
    ] {
        assert!(file(&app, world).contains_chunk(pos), "{pos}");
    }
    assert!(app.world().get::<Unsaved>(floor).is_none());
    close(&mut app, world);

    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn request_chunk_loads_saved_chunks_instead_of_generating() {
    let (dir, path) = temp_world("request-load");
    let mut app = application(false, true);
    let world = open_ok(&mut app, &path);
    let dirt = block(&app, "dirt");
    let generator = flat(&app, "grass", 3);
    file_mut(&mut app, world)
        .set_generator(Some(generator))
        .unwrap();
    let pos = ChunkPos::new(1, 0, -1);
    let chunk = request(&mut app, world, pos).unwrap();
    app.world_mut()
        .get_mut::<BChunk>(chunk)
        .unwrap()
        .set_block_unchecked(LocalPos::new(4, 8, 4), &dirt);
    app.update();
    save(&mut app, world);
    unload(&mut app, world, pos);
    close(&mut app, world);

    // Reopen with a generator that would make a different chunk.
    let world = open_ok(&mut app, &path);
    let generator = flat(&app, "dirt", 0);
    file_mut(&mut app, world)
        .set_generator(Some(generator))
        .unwrap();
    let chunk = request(&mut app, world, pos).unwrap();
    assert_eq!(chunk_block(&app, chunk, LocalPos::new(4, 8, 4)), dirt);
    assert_eq!(
        chunk_block(&app, chunk, LocalPos::new(0, 0, 0)),
        block(&app, "grass")
    );
    // A loaded chunk is not flagged as changed.
    assert!(app.world().get::<Unsaved>(chunk).is_none());
    close(&mut app, world);

    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn locked_chunks_block_creation_but_not_loading() {
    let (dir, path) = temp_world("lock");
    let mut app = application(false, true);
    let world = open_ok(&mut app, &path);
    let saved = ChunkPos::new(0, 0, 0);
    request(&mut app, world, saved).unwrap();
    save(&mut app, world);
    unload(&mut app, world, saved);

    file_mut(&mut app, world).set_chunks_locked(true).unwrap();
    let missing = ChunkPos::new(1, 0, 0);
    assert!(matches!(
        request(&mut app, world, missing),
        Err(WorldFileError::ChunksLocked(pos)) if pos == missing
    ));
    request(&mut app, world, saved).unwrap();

    file_mut(&mut app, world).set_chunks_locked(false).unwrap();
    request(&mut app, world, missing).unwrap();
    close(&mut app, world);

    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn bounds_allow_the_boundary_and_refuse_past_it() {
    let (dir, path) = temp_world("bounds");
    let mut app = application(false, true);
    let world = open_ok(&mut app, &path);
    for value in ["1", "(1,2,1)", "(1,-2,3,3,0,4)"] {
        file_mut(&mut app, world)
            .set_setting(keys::MAX_WORLD_SIZE, value)
            .unwrap();
        let bounds = file(&app, world).bounds().unwrap();
        for corner in [bounds.min(), bounds.max()] {
            request(&mut app, world, corner).unwrap_or_else(|error| panic!("{value}: {error}"));
        }
        for axis in [IVec3::X, IVec3::Y, IVec3::Z] {
            for past in [
                ChunkPos(*bounds.min() - axis),
                ChunkPos(*bounds.max() + axis),
            ] {
                assert!(
                    matches!(
                        request(&mut app, world, past),
                        Err(WorldFileError::OutOfBounds(pos)) if pos == past
                    ),
                    "{value}: {past}"
                );
            }
        }
    }

    // null removes the limit.
    file_mut(&mut app, world)
        .set_setting(keys::MAX_WORLD_SIZE, "null")
        .unwrap();
    let far = ChunkPos::new(40, 0, 0);
    request(&mut app, world, far).unwrap();
    save(&mut app, world);
    unload(&mut app, world, far);

    // Chunks the file already has still load outside the bounds.
    file_mut(&mut app, world)
        .set_bounds(Some(WorldBounds::from_radius(0)))
        .unwrap();
    request(&mut app, world, far).unwrap();
    let id = file_mut(&mut app, world).load(far);
    assert!(matches!(
        loaded(&mut app, world, id),
        Err(WorldFileError::AlreadyLoaded(_))
    ));
    close(&mut app, world);

    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn version_2_worlds_migrate() {
    let (dir, path) = temp_world("migrate");
    let mut app = application(false, true);
    let world = open_ok(&mut app, &path);
    let pos = ChunkPos::new(2, 0, 2);
    request(&mut app, world, pos).unwrap();
    save(&mut app, world);
    close(&mut app, world);

    // Turn the file back into a version 2 world.
    let db = rusqlite::Connection::open(&path).unwrap();
    legacy_sqlite::downgrade_to_v7(&db);
    db.execute_batch(
        "DROP TABLE world_settings;
         ALTER TABLE chunks DROP COLUMN block_states;
         ALTER TABLE chunks DROP COLUMN compositions;
         ALTER TABLE actors DROP COLUMN fixed_turn;
         ALTER TABLE actors DROP COLUMN logical_x;
         ALTER TABLE actors DROP COLUMN logical_y;
         ALTER TABLE actors DROP COLUMN logical_z;
         UPDATE meta SET format_version = 2;
         PRAGMA user_version = 2;",
    )
    .unwrap();
    drop(db);

    let world = open_ok(&mut app, &path);
    assert!(file(&app, world).contains_chunk(pos));
    assert_eq!(file(&app, world).settings().count(), 0);
    file_mut(&mut app, world)
        .set_setting("awgen.after-migration", "yes")
        .unwrap();
    save(&mut app, world);
    close(&mut app, world);

    let db = rusqlite::Connection::open(&path).unwrap();
    let version: i64 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    let meta: i64 = db
        .query_row("SELECT format_version FROM meta", [], |row| row.get(0))
        .unwrap();
    assert_eq!((version, meta), (8, 8));
    drop(db);
    assert_eq!(
        db_settings(&path),
        [("awgen.after-migration".to_owned(), "yes".to_owned())]
    );

    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn auto_save_writes_changed_settings() {
    let (dir, path) = temp_world("auto-save-settings");
    let mut app = application(false, true);
    let world = open_ok(&mut app, &path);
    let mut world_file = file_mut(&mut app, world);
    world_file.set_auto_save(Some(AutoSave {
        delay: Duration::from_millis(20),
        max_delay: Duration::from_millis(100),
        max_batch_size: std::num::NonZeroUsize::new(8).unwrap(),
    }));
    world_file.set_setting("awgen.auto", "saved").unwrap();
    let start = Instant::now();
    while db_settings(&path).is_empty() {
        app.update();
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "settings not saved"
        );
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        db_settings(&path),
        [("awgen.auto".to_owned(), "saved".to_owned())]
    );
    close(&mut app, world);

    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn open_waits_for_packs_on_another_source() {
    let (dir, path) = temp_world("pack-source");
    let mut app = application(false, true);
    let world = open_ok(&mut app, &path);
    let generator = flat(&app, "grass", 1);
    file_mut(&mut app, world)
        .set_generator(Some(generator))
        .unwrap();
    request(&mut app, world, ChunkPos::new(0, 0, 0)).unwrap();
    save(&mut app, world);
    close(&mut app, world);
    drop(app);

    // The terrain pack is only on packs://, and is still loading.
    let mut app = application(true, false);
    let options = PackLoadOptions::default().with_pack_source("packs");
    let world_file = SqliteWorld::open_with_options(&path, options).unwrap();
    let world = app.world_mut().spawn((BWorld::default(), world_file)).id();
    for _ in 0 .. 50 {
        app.update();
        assert!(
            file_mut(&mut app, world).poll().is_none(),
            "opened before the pack loaded"
        );
        thread::sleep(Duration::from_millis(2));
    }
    app.world()
        .resource::<PackGate>()
        .0
        .store(true, Ordering::Release);
    let WorldFileEvent::Opened(result) = event(&mut app, world) else {
        panic!("expected open completion");
    };
    result.unwrap();
    assert!(
        file(&app, world)
            .manifest_packs()
            .any(|name| name == "terrain")
    );
    assert_eq!(file(&app, world).generator().unwrap().kind(), "flat");
    close(&mut app, world);

    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}
