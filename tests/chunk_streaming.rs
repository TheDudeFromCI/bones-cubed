#![cfg(feature = "sqlite")]
//! Chunk streaming with load and unload anchors.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use bevy::asset::AssetPlugin;
use bevy::asset::io::memory::{Dir, MemoryAssetReader};
use bevy::asset::io::{AssetSourceBuilder, AssetSourceId};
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
    ChunkLoadAnchor,
    ChunkStreaming,
    ChunkUnloadAnchor,
    ChunkUnloading,
    SqliteWorld,
    SqliteWorldPlugin,
    StreamRadius,
    UnloadRadius,
    WorldFileEvent,
};
use bones_cubed::world::generator::{FlatGenerator, WorldGenerator};
use bones_cubed::world::pack::{ContentRegistry, Pack};
use bones_cubed::world::pos::{BlockPos, ChunkPos};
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

fn application() -> App {
    let root = Dir::default();
    insert_asset_directory(&root, Path::new("assets/terrain"));
    let mut app = App::new();
    app.register_asset_source(
        AssetSourceId::Default,
        AssetSourceBuilder::new(move || Box::new(MemoryAssetReader { root: root.clone() })),
    );
    app.add_plugins((
        MinimalPlugins,
        TransformPlugin,
        AssetPlugin::default(),
        #[cfg(feature = "render")]
        ImagePlugin::default(),
        #[cfg(feature = "render")]
        MeshPlugin,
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
    let pack: Handle<Pack> = app
        .world()
        .resource::<AssetServer>()
        .load("terrain/terrain.pack");
    app.insert_resource(Packs(pack.clone()));
    wait_until(&mut app, "pack", |app| {
        app.world()
            .resource::<AssetServer>()
            .is_loaded_with_dependencies(pack.id())
            && app
                .world()
                .resource::<ContentRegistry>()
                .contains_pack("terrain")
    });
    app
}

/// Updates the app until `done` holds, for at most ten seconds.
fn wait_until(app: &mut App, what: &str, mut done: impl FnMut(&mut App) -> bool) {
    let start = Instant::now();
    loop {
        app.update();
        if done(app) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out: {what}"
        );
        thread::sleep(Duration::from_millis(2));
    }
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

/// Opens a world with a flat grass generator.
fn open(app: &mut App, path: &Path) -> Entity {
    let file = SqliteWorld::open(path).unwrap();
    let world = app.world_mut().spawn((BWorld::default(), file)).id();
    let WorldFileEvent::Opened(result) = event(app, world) else {
        panic!("expected open completion");
    };
    result.unwrap();
    let registry = app.world().resource::<ContentRegistry>();
    let generator: Arc<dyn WorldGenerator> =
        Arc::new(FlatGenerator::new(registry, block(app, "grass"), 3).unwrap());
    file_mut(app, world).set_generator(Some(generator)).unwrap();
    world
}

fn close(app: &mut App, world: Entity) {
    let id = file_mut(app, world).close();
    loop {
        match event(app, world) {
            WorldFileEvent::Closed(closed, result) if closed == id => break result.unwrap(),
            WorldFileEvent::Saved(_, result) => result.unwrap(),
            other => panic!("unexpected close event: {other:?}"),
        }
    }
    app.world_mut().despawn(world);
}

fn loaded(app: &App, world: Entity) -> Vec<ChunkPos> {
    let mut chunks: Vec<_> = app
        .world()
        .get::<BWorld>(world)
        .unwrap()
        .chunks()
        .map(|(pos, _)| pos)
        .collect();
    chunks.sort_by_key(|pos| (pos.x, pos.y, pos.z));
    chunks
}

fn sorted(mut chunks: Vec<ChunkPos>) -> Vec<ChunkPos> {
    chunks.sort_by_key(|pos| (pos.x, pos.y, pos.z));
    chunks
}

/// The chunks within a horizontal radius of one around `center`.
fn plus(center: ChunkPos) -> Vec<ChunkPos> {
    sorted(
        [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .map(|(x, z)| ChunkPos::new(center.x + x, center.y, center.z + z))
            .collect(),
    )
}

fn idle(app: &App, world: Entity) -> bool {
    !app.world().get::<ChunkStreaming>(world).unwrap().is_busy()
}

#[test]
fn load_anchor_generates_chunks_and_adds_an_unload_anchor() {
    let (dir, path) = temp_world("stream-generate");
    let mut app = application();
    let world = open(&mut app, &path);
    let anchor = app
        .world_mut()
        .spawn((
            Transform::from_xyz(8.0, 4.0, 8.0),
            ChunkLoadAnchor::new(world, StreamRadius::new(1, 0)).with_generation(true),
        ))
        .id();
    app.update();
    let unload = app.world().get::<ChunkUnloadAnchor>(anchor).unwrap();
    assert_eq!(unload.world, world);
    assert_eq!(
        unload.radius,
        UnloadRadius::Margin(ChunkUnloadAnchor::DEFAULT_MARGIN)
    );
    assert!(app.world().get::<ChunkStreaming>(world).is_some());

    let expected = plus(ChunkPos::new(0, 0, 0));
    wait_until(&mut app, "streamed chunks", |app| {
        loaded(app, world) == expected && idle(app, world)
    });
    // Streamed results are not reported.
    assert!(file_mut(&mut app, world).poll().is_none());
    // Generated chunks are filled by the generator.
    let chunk = app
        .world()
        .get::<BWorld>(world)
        .unwrap()
        .get_chunk(ChunkPos::new(0, 0, 0))
        .unwrap();
    let grass = block(&app, "grass");
    assert_eq!(
        app.world()
            .get::<bones_cubed::world::chunk::BChunk>(chunk)
            .unwrap()
            .get_block(bones_cubed::world::pos::LocalPos::new(0, 0, 0)),
        &grass
    );
    for _ in 0 .. 20 {
        app.update();
    }
    assert_eq!(loaded(&app, world), expected);
    close(&mut app, world);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn load_anchor_without_generation_only_loads_saved_chunks() {
    let (dir, path) = temp_world("stream-saved");
    let mut app = application();
    let world = open(&mut app, &path);
    let saved = [
        ChunkPos::new(0, 0, 0),
        ChunkPos::new(2, 0, 0),
        ChunkPos::new(9, 0, 0),
    ];
    for pos in saved {
        let id = file_mut(&mut app, world).request_chunk(pos);
        loop {
            if let WorldFileEvent::Loaded(loaded, result) = event(&mut app, world)
                && loaded == id
            {
                result.unwrap();
                break;
            }
        }
    }
    let id = file_mut(&mut app, world).save_world();
    assert!(matches!(event(&mut app, world), WorldFileEvent::Saved(saved, Ok(())) if saved == id));
    close(&mut app, world);

    let world = open(&mut app, &path);
    assert!(loaded(&app, world).is_empty());
    app.world_mut()
        .spawn(ChunkLoadAnchor::new(world, StreamRadius::new(3, 1)).at(BlockPos::new(1, 1, 1)));
    wait_until(&mut app, "saved chunks", |app| {
        loaded(app, world) == vec![ChunkPos::new(0, 0, 0), ChunkPos::new(2, 0, 0)]
            && idle(app, world)
    });
    for _ in 0 .. 20 {
        app.update();
    }
    assert_eq!(
        loaded(&app, world),
        vec![ChunkPos::new(0, 0, 0), ChunkPos::new(2, 0, 0)]
    );
    close(&mut app, world);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn moving_anchor_unloads_chunks_outside_every_unload_anchor() {
    let (dir, path) = temp_world("stream-move");
    let mut app = application();
    let world = open(&mut app, &path);
    app.world_mut().entity_mut(world).insert(ChunkUnloading);
    // A second anchor keeps the chunks around it.
    app.world_mut()
        .spawn(ChunkUnloadAnchor::new(world, StreamRadius::new(0, 0)).at(BlockPos::new(0, 0, 0)));
    let anchor = app
        .world_mut()
        .spawn((
            Transform::default(),
            ChunkLoadAnchor::new(world, StreamRadius::new(1, 0)).with_generation(true),
            ChunkUnloadAnchor::with_margin(world, StreamRadius::new(0, 0)),
        ))
        .id();
    let start = plus(ChunkPos::new(0, 0, 0));
    wait_until(&mut app, "first chunks", |app| {
        loaded(app, world) == start && idle(app, world)
    });

    app.world_mut()
        .get_mut::<Transform>(anchor)
        .unwrap()
        .translation = Vec3::new(10.0 * 16.0, 0.0, 0.0);
    let mut expected = plus(ChunkPos::new(10, 0, 0));
    expected.push(ChunkPos::new(0, 0, 0));
    let expected = sorted(expected);
    wait_until(&mut app, "moved chunks", |app| {
        loaded(app, world) == expected && idle(app, world)
    });

    // Without anchors, the world unloads everything.
    app.world_mut().despawn(anchor);
    let fixed: Vec<Entity> = app
        .world_mut()
        .query_filtered::<Entity, With<ChunkUnloadAnchor>>()
        .iter(app.world())
        .collect();
    for entity in fixed {
        app.world_mut().despawn(entity);
    }
    wait_until(&mut app, "no chunks", |app| loaded(app, world).is_empty());
    close(&mut app, world);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn grace_period_keeps_chunks_for_a_while() {
    let (dir, path) = temp_world("stream-grace");
    let mut app = application();
    let world = open(&mut app, &path);
    app.world_mut().entity_mut(world).insert(ChunkUnloading);
    let grace = Duration::from_millis(800);
    let anchor = app
        .world_mut()
        .spawn((
            Transform::default(),
            ChunkLoadAnchor::new(world, StreamRadius::new(0, 0)).with_generation(true),
            ChunkUnloadAnchor::with_margin(world, StreamRadius::new(0, 0)).with_grace_period(grace),
        ))
        .id();
    wait_until(&mut app, "first chunk", |app| {
        loaded(app, world) == vec![ChunkPos::new(0, 0, 0)] && idle(app, world)
    });
    // Wait for an unload check to see the anchor's chunk.
    for _ in 0 .. 10 {
        app.update();
        thread::sleep(Duration::from_millis(40));
    }

    app.world_mut()
        .get_mut::<Transform>(anchor)
        .unwrap()
        .translation = Vec3::new(-16.0, 0.0, 0.0);
    let moved = Instant::now();
    wait_until(&mut app, "next chunk", |app| {
        loaded(app, world).contains(&ChunkPos::new(-1, 0, 0))
    });
    // The old chunk is still protected.
    assert!(loaded(&app, world).contains(&ChunkPos::new(0, 0, 0)));
    wait_until(&mut app, "old chunk unloaded", |app| {
        loaded(app, world) == vec![ChunkPos::new(-1, 0, 0)]
    });
    // The protection began at the check before the move, at most a check
    // interval earlier.
    assert!(moved.elapsed() >= grace - Duration::from_millis(400));
    close(&mut app, world);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn worlds_without_the_unloading_marker_keep_their_chunks() {
    let (dir, path) = temp_world("stream-keep");
    let mut app = application();
    let world = open(&mut app, &path);
    let anchor = app
        .world_mut()
        .spawn((
            Transform::default(),
            ChunkLoadAnchor::new(world, StreamRadius::new(0, 0)).with_generation(true),
        ))
        .id();
    wait_until(&mut app, "first chunk", |app| {
        loaded(app, world) == vec![ChunkPos::new(0, 0, 0)] && idle(app, world)
    });
    app.world_mut()
        .get_mut::<Transform>(anchor)
        .unwrap()
        .translation = Vec3::new(5.0 * 16.0, 0.0, 0.0);
    wait_until(&mut app, "second chunk", |app| {
        loaded(app, world).len() == 2 && idle(app, world)
    });
    app.world_mut().despawn(anchor);
    for _ in 0 .. 30 {
        app.update();
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        loaded(&app, world),
        vec![ChunkPos::new(0, 0, 0), ChunkPos::new(5, 0, 0)]
    );

    // The marker turns unloading on.
    app.world_mut().entity_mut(world).insert(ChunkUnloading);
    wait_until(&mut app, "no chunks", |app| loaded(app, world).is_empty());
    close(&mut app, world);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}
