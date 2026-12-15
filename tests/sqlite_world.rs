#![cfg(feature = "sqlite")]

#[path = "support/legacy_sqlite.rs"]
mod legacy_sqlite;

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
    ChunkData,
    PackLoadMode,
    PackLoadOptions,
    RequestId,
    SqliteWorld,
    SqliteWorldPlugin,
    Unsaved,
    WorldFileError,
    WorldFileEvent,
    chunk_from_key,
    copy_world,
};
use bones_cubed::world::builtin::BuiltinContent;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::deletion::MarkedForDeletion;
use bones_cubed::world::fixed_actor::{FixedActor, FixedActorRotation, FixedActorTypes};
use bones_cubed::world::logical_pos::LogicalPos;
use bones_cubed::world::pack::{ContentRegistry, Pack};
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
    for pack in ["assets/terrain", "assets/placement", "assets/house"] {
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
        // Gizmo systems need it. The editor turns the feature on in
        // workspace builds.
        #[cfg(feature = "gizmos")]
        bevy::gizmos::GizmoPlugin,
        BonesCubedPlugin,
        SqliteWorldPlugin,
    ));
    #[cfg(feature = "gizmos")]
    app.init_asset::<bevy::gizmos::GizmoAsset>();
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
        if let Some(event) = file_mut(app).poll() {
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
    app.world_mut()
        .entity_mut(parent)
        .insert(SqliteWorld::open_with_options(path, options.with_air(air)).unwrap());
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
    let mut file = file_mut(app);
    let world = file.save_world();
    let actors = file.save_actors();
    save_result(app, world).unwrap();
    save_result(app, actors).unwrap();
}

fn load(app: &mut App, pos: ChunkPos) -> Result<Entity, WorldFileError> {
    let request = file_mut(app).load(pos);
    match event(app) {
        WorldFileEvent::Loaded(id, result) if id == request => result,
        other => panic!("unexpected load event: {other:?}"),
    }
}

/// The only open world file in single-world tests.
fn file_entity(app: &mut App) -> Entity {
    let ecs = app.world_mut();
    ecs.query_filtered::<Entity, With<SqliteWorld>>()
        .single(ecs)
        .expect("one SQLite world")
}

fn file_mut(app: &mut App) -> Mut<'_, SqliteWorld> {
    let entity = file_entity(app);
    app.world_mut().get_mut::<SqliteWorld>(entity).unwrap()
}

fn file_ref(app: &App) -> &SqliteWorld {
    let mut files = app
        .world()
        .iter_entities()
        .filter_map(|entity| entity.get::<SqliteWorld>());
    let file = files.next().expect("one SQLite world");
    assert!(files.next().is_none(), "one SQLite world");
    file
}

fn delete(app: &mut App, entity: Entity) {
    app.world_mut().entity_mut(entity).insert(MarkedForDeletion);
    app.world_mut().despawn(entity);
}

fn chunk_positions(app: &App) -> Vec<ChunkPos> {
    let mut positions: Vec<_> = file_ref(app).chunk_positions().collect();
    positions.sort_by_key(|pos| (pos.x, pos.y, pos.z));
    positions
}

fn unload(app: &mut App, pos: ChunkPos) {
    let request = file_mut(app).unload(pos);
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

    assert!(!path.exists());
    for exists in [false, true] {
        if exists {
            std::fs::File::create(&path).unwrap();
        }
        app.world_mut()
            .entity_mut(parent)
            .insert(SqliteWorld::open_existing(&path, PackLoadOptions::default()).unwrap());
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
fn generated_brick_blocks_round_trip_in_a_world() {
    let (dir, path) = temp_world("generated-brick");
    let ids = ["", "#ramp", "#slab", "#edge", "#corner", "#stairs"]
        .map(|suffix| format!("<block:house:brick{suffix}>").parse().unwrap());
    let mut app = application(false);
    let pack: Handle<Pack> = app
        .world()
        .resource::<AssetServer>()
        .load("house/house.pack");
    spin(&mut app, |ecs| {
        ecs.resource::<ContentRegistry>().contains_pack("house")
    });
    let ecs = app.world_mut();
    let air = ecs.resource::<BuiltinContent>().air().clone();
    let mut chunk = BChunk::new(ChunkPos::default(), air.clone());
    let registry = ecs.resource::<ContentRegistry>();
    for (i, id) in ids.iter().enumerate() {
        let block = registry.handle(id).unwrap().clone().typed::<Block>();
        chunk.set_block_with_state_unchecked(LocalPos::new(i as i32, 0, 0), &block, i as u16);
    }
    let world = ecs.spawn(BWorld::default()).id();
    ecs.spawn((ChildOf(world), chunk));
    open(&mut app, &path, world, air);
    saved(&mut app);
    let close = file_mut(&mut app).close();
    closed(&mut app, close).unwrap();
    drop(pack);
    drop(app);

    // Reopen in a fresh app with its own asset handles, as the editor does.
    let mut app = application(false);
    app.update();
    let ecs = app.world_mut();
    let pack = ecs.resource::<AssetServer>().load("house/house.pack");
    let air = ecs.resource::<BuiltinContent>().air().clone();
    let world = ecs.spawn(BWorld::default()).id();
    open_with_options(
        &mut app,
        &path,
        world,
        air,
        PackLoadOptions::default().with_pack(pack),
    )
    .unwrap();
    let chunk = load(&mut app, ChunkPos::default()).unwrap();
    let ecs = app.world();
    let registry = ecs.resource::<ContentRegistry>();
    let chunk = ecs.get::<BChunk>(chunk).unwrap();
    for (i, id) in ids.iter().enumerate() {
        let (block, state) = chunk.get_block_with_state(LocalPos::new(i as i32, 0, 0));
        assert_eq!(registry.id(block), Some(id));
        assert_eq!(state, i as u16);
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
    let other_state = LocalPos::new(14, 2, 7);
    let composite_cell = LocalPos::new(13, 2, 7);

    let mut app = application(true);
    app.register_actor_state::<Legacy>();
    let ecs = app.world_mut();
    let server = ecs.resource::<AssetServer>();
    let air: Handle<Block> = server.load("terrain/blocks/air.block");
    let dirt: Handle<Block> = server.load("terrain/blocks/dirt.block");
    let slab: Handle<Block> = server.load("terrain/blocks/dirt_slab.block");
    let door = server.load("placement/actors/door.actor");
    let proto = server.load("placement/actors/proto.actor");
    let composite = ecs.resource::<BuiltinContent>().composite().clone();
    let parent = ecs.spawn(BWorld::default()).id();
    let mut base = BChunk::new(lower, air.clone());
    base.set_block_with_state_unchecked(sample, &dirt, 17);
    base.set_block_with_state_unchecked(other_state, &dirt, 2);
    // An unused composition first, so the cell's index is not 0.
    base.add_composition(vec![(dirt.clone(), 5)]).unwrap();
    let index = base
        .add_composition(vec![(slab.clone(), 3), (dirt.clone(), 17)])
        .unwrap();
    assert_eq!(index, 1);
    base.set_block_with_state_unchecked(composite_cell, &composite, index);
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
                chunks.try_place_rotated_fixed_actor(
                    worlds.get(parent).unwrap(),
                    anchor,
                    &marker,
                    &air,
                    uuid,
                    FixedActorRotation::Left,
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
    assert_eq!(
        ecs.get::<LogicalPos>(moving),
        Some(&LogicalPos::new(3, 2, 4))
    );
    assert_eq!(ecs.get::<LogicalPos>(fixed), Some(&LogicalPos(anchor)));
    open(&mut app, &path, parent, air);
    app.world_mut().entity_mut(moving).insert(Legacy(7));
    app.world_mut().get_mut::<Health>(moving).unwrap().0 = 42;
    app.world_mut().get_mut::<Health>(fixed).unwrap().0 = 43;
    assert_eq!(chunk_positions(&app), []);
    saved(&mut app);
    assert_eq!(chunk_positions(&app), [lower, upper]);

    // The visual position moves into the next chunk, but the actor is saved
    // in the chunk of its logical position.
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
    let saved_position = |db: &rusqlite::Connection| -> (i64, i64) {
        db.query_row(
            "SELECT chunk, logical_y FROM actors WHERE uuid = ?1",
            [*moving_uuid.0.as_bytes()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map(|(chunk, logical_y)| (i64::from(chunk_from_key(chunk).unwrap().y), logical_y))
        .unwrap()
    };
    assert_eq!(saved_position(&db), (0, 2));

    app.world_mut().get_mut::<LogicalPos>(moving).unwrap().y = 17;
    saved(&mut app);
    assert_eq!(saved_position(&db), (1, 17));
    let fixed_logical: Option<i64> = db
        .query_row(
            "SELECT logical_x FROM actors WHERE uuid = ?1",
            [*fixed_uuid.0.as_bytes()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(fixed_logical, None);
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
    let request = file_mut(&mut app).save_chunks([lower]);
    save_result(&mut app, request).unwrap();
    let top = load(&mut app, upper).unwrap();
    let ecs = app.world_mut();
    let base_entity = base;
    let base = ecs.get::<BChunk>(base_entity).unwrap();
    assert_eq!(
        base.get_block(sample).path().unwrap().path().to_str(),
        Some("terrain/blocks/dirt.block")
    );
    assert_eq!(base.get_block_with_state(sample).1, 17);
    assert_eq!(
        base.get_block_with_state(other_state),
        (base.get_block(sample), 2)
    );
    // Compositions load in order, so composite states still match.
    let (block, index) = base.get_block_with_state(composite_cell);
    assert_eq!(block, ecs.resource::<BuiltinContent>().composite());
    assert_eq!(base.compositions().len(), 2);
    let parts: Vec<_> = base
        .composition(index)
        .unwrap()
        .iter()
        .map(|(block, state)| {
            (
                block.path().unwrap().path().to_str().unwrap().to_owned(),
                *state,
            )
        })
        .collect();
    assert_eq!(
        parts,
        [
            ("terrain/blocks/dirt_slab.block".to_owned(), 3),
            ("terrain/blocks/dirt.block".to_owned(), 17)
        ]
    );
    let fixed = base.get_fixed_actor(anchor.local_pos()).unwrap();
    assert_eq!(
        ecs.get::<FixedActor>(fixed).unwrap().rotation(),
        FixedActorRotation::Left
    );
    assert!((ecs.get::<Transform>(fixed).unwrap().rotation * Vec3::X).abs_diff_eq(Vec3::Z, 0.0001));
    assert_eq!(
        ecs.get::<BChunk>(top).unwrap().get_fixed_actor(border),
        Some(fixed)
    );
    assert_eq!(ecs.get::<ActorUuid>(fixed), Some(&fixed_uuid));
    assert_eq!(ecs.get::<LogicalPos>(fixed), Some(&LogicalPos(anchor)));
    let mut actors = ecs.query::<(&ActorUuid, &Health, &Energy, &Transform, &LogicalPos)>();
    let (uuid, health, energy, pose, logical) = actors
        .iter(ecs)
        .find(|(uuid, ..)| **uuid == moving_uuid)
        .unwrap();
    assert_eq!(health.0, 42);
    assert_eq!(energy.0, 77);
    assert_eq!(pose.translation, Vec3::new(3.0, 17.5, 4.0));
    assert_eq!(*logical, LogicalPos::new(3, 17, 4));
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
    let request = file_mut(&mut app).save_actors();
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

    delete(&mut app, restored);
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

fn temp_world(prefix: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("bones-cubed-{prefix}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("world.sqlite");
    (dir, path)
}

fn count_rows(db: &rusqlite::Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn actor_row_exists(db: &rusqlite::Connection, uuid: ActorUuid) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM actors WHERE uuid = ?1)",
        [*uuid.0.as_bytes()],
        |row| row.get(0),
    )
    .unwrap()
}

/// Runs frames until the condition holds, failing after a timeout.
fn wait_for(app: &mut App, what: &str, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    loop {
        app.update();
        if condition() {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "timed out: {what}"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

/// Runs enough frames for any queued deletion to reach the database.
fn settle(app: &mut App) {
    for _ in 0 .. 20 {
        app.update();
        thread::sleep(Duration::from_millis(2));
    }
}

fn place_door(app: &mut App, world: Entity, anchor: BlockPos, air: Handle<Block>) -> Entity {
    let ecs = app.world_mut();
    let door = ecs
        .resource::<AssetServer>()
        .load("placement/actors/door.actor");
    let marker = ecs.resource_scope(|ecs, mut types: Mut<FixedActorTypes>| {
        types.register_sized(
            &mut ecs.resource_mut::<Assets<Block>>(),
            door,
            "Door",
            UVec3::new(1, 2, 1),
        )
    });
    ecs.run_system_once_with(
        move |In((world, marker, air)): In<(Entity, Handle<Block>, Handle<Block>)>,
              worlds: Query<&BWorld>,
              mut chunks: BChunkWriter| {
            chunks.try_place_fixed_actor(
                worlds.get(world).unwrap(),
                anchor,
                &marker,
                &air,
                ActorUuid::default(),
            )
        },
        (world, marker, air),
    )
    .unwrap()
    .unwrap()
}

#[test]
fn despawning_without_a_mark_unloads_and_keeps_saved_rows() {
    let (dir, path) = temp_world("unload");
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
    let child = ecs
        .spawn((ChildOf(chunk), ActorInstance(proto.clone())))
        .id();
    let child_uuid = *ecs.get::<ActorUuid>(child).unwrap();
    let free = ecs
        .spawn((
            ChildOf(world),
            ActorInstance(proto),
            Transform::from_translation(pos.as_vec3() * 16.0 + 1.0),
        ))
        .id();
    let free_uuid = *ecs.get::<ActorUuid>(free).unwrap();
    open(&mut app, &path, world, air);
    saved(&mut app);
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(count_rows(&db, "SELECT count(*) FROM actors"), 2);

    // A single actor despawned without a mark is unloaded.
    app.world_mut().despawn(free);
    settle(&mut app);
    assert!(actor_row_exists(&db, free_uuid));

    // So is a chunk and the actors despawned with it.
    app.world_mut().despawn(chunk);
    settle(&mut app);
    assert!(actor_row_exists(&db, child_uuid));
    assert_eq!(count_rows(&db, "SELECT count(*) FROM chunks"), 1);
    assert!(file_ref(&app).contains_chunk(pos));

    let reloaded = load(&mut app, pos).unwrap();
    let ecs = app.world_mut();
    let mut actors = ecs.query::<(&ActorUuid, &ChildOf)>();
    let uuids: Vec<_> = actors.iter(ecs).map(|(uuid, _)| *uuid).collect();
    assert!(uuids.contains(&child_uuid));
    assert!(
        uuids.contains(&free_uuid),
        "both actors are saved in the chunk"
    );
    assert!(ecs.get_entity(reloaded).is_ok());

    // Despawning the whole world entity unloads everything.
    app.world_mut().despawn(world);
    settle(&mut app);
    assert_eq!(count_rows(&db, "SELECT count(*) FROM actors"), 2);
    assert_eq!(count_rows(&db, "SELECT count(*) FROM chunks"), 1);

    drop(db);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn marked_actors_and_chunks_are_deleted() {
    let (dir, path) = temp_world("delete");
    let mut app = application(true);
    let ecs = app.world_mut();
    let server = ecs.resource::<AssetServer>();
    let air: Handle<Block> = server.load("terrain/blocks/air.block");
    let proto = server.load("placement/actors/proto.actor");
    let lower = ChunkPos::default();
    let upper = ChunkPos::new(0, 1, 0);
    let other = ChunkPos::new(5, 0, 0);
    let world = ecs.spawn(BWorld::default()).id();
    let lower_chunk = ecs
        .spawn((ChildOf(world), BChunk::new(lower, air.clone())))
        .id();
    let upper_chunk = ecs
        .spawn((ChildOf(world), BChunk::new(upper, air.clone())))
        .id();
    let other_chunk = ecs
        .spawn((ChildOf(world), BChunk::new(other, air.clone())))
        .id();
    let spawn_actor = |ecs: &mut World, parent: Entity, at: Vec3| {
        let entity = ecs
            .spawn((
                ChildOf(parent),
                ActorInstance(proto.clone()),
                Transform::from_translation(at),
            ))
            .id();
        (entity, *ecs.get::<ActorUuid>(entity).unwrap())
    };
    let (kept, kept_uuid) = spawn_actor(ecs, other_chunk, Vec3::splat(1.0));
    let (removed, removed_uuid) = spawn_actor(ecs, other_chunk, Vec3::splat(2.0));
    let (_, child_uuid) = spawn_actor(ecs, upper_chunk, Vec3::splat(3.0));
    // Saved in the upper chunk, but parented to the world, so it outlives it.
    let (free, free_uuid) = spawn_actor(ecs, world, Vec3::new(4.0, 20.0, 4.0));
    let door = place_door(&mut app, world, BlockPos::new(1, 15, 2), air.clone());
    let door_uuid = *app.world().get::<ActorUuid>(door).unwrap();
    open(&mut app, &path, world, air);
    saved(&mut app);
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(count_rows(&db, "SELECT count(*) FROM actors"), 5);
    assert_eq!(chunk_positions(&app), [lower, upper, other]);

    delete(&mut app, removed);
    wait_for(&mut app, "actor row deleted", || {
        !actor_row_exists(&db, removed_uuid)
    });
    assert!(actor_row_exists(&db, kept_uuid));
    assert!(app.world().get_entity(kept).is_ok());

    delete(&mut app, upper_chunk);
    // Wait for the app to apply the worker's reply to its chunk index.
    spin(&mut app, |ecs| {
        !ecs.get::<SqliteWorld>(world).unwrap().contains_chunk(upper)
    });
    assert_eq!(count_rows(&db, "SELECT count(*) FROM chunks"), 2);
    assert!(!actor_row_exists(&db, child_uuid));
    assert!(
        !actor_row_exists(&db, door_uuid),
        "a fixed actor crossing into the chunk is deleted with it"
    );
    assert!(actor_row_exists(&db, free_uuid));
    assert!(app.world().get_entity(free).is_ok());
    assert!(app.world().get_entity(door).is_err());
    assert!(app.world().get_entity(lower_chunk).is_ok());
    assert!(file_ref(&app).contains_chunk(lower));
    assert!(
        matches!(load(&mut app, upper), Err(WorldFileError::MissingChunk(pos)) if pos == upper)
    );

    drop(db);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn undoing_chunk_removal_restores_blocks_and_cross_chunk_actor_state() {
    use bones_cubed::edit::queue::{EditEvent, EditQueue};
    use bones_cubed::sqlite::ChunkEdit;

    let (dir, path) = temp_world("undo-chunk");
    let mut app = application(true);
    let ecs = app.world_mut();
    let server = ecs.resource::<AssetServer>();
    let air: Handle<Block> = server.load("terrain/blocks/air.block");
    let dirt: Handle<Block> = server.load("terrain/blocks/dirt.block");
    let world = ecs.spawn((BWorld::default(), EditQueue::default())).id();
    let lower = ChunkPos::default();
    let upper = ChunkPos::new(0, 1, 0);
    let mut chunk = BChunk::new(upper, air.clone());
    let dirt_pos = LocalPos::new(3, 0, 2);
    chunk.set_block_unchecked(dirt_pos, &dirt);
    let upper_entity = ecs.spawn((ChildOf(world), chunk)).id();
    let lower_entity = ecs
        .spawn((ChildOf(world), BChunk::new(lower, air.clone())))
        .id();
    let bottom = BlockPos::new(1, 15, 2);
    let door = place_door(&mut app, world, bottom, air.clone());
    let uuid = *app.world().get::<ActorUuid>(door).unwrap();
    open(&mut app, &path, world, air.clone());
    app.world_mut().get_mut::<Health>(door).unwrap().0 = 42;
    saved(&mut app);

    app.world_mut()
        .get_mut::<EditQueue>(world)
        .unwrap()
        .push_world(ChunkEdit::remove(upper));
    app.update();
    assert!(app.world().get_entity(upper_entity).is_err());
    assert!(app.world().get_entity(door).is_err());
    assert_eq!(
        app.world()
            .get::<BChunk>(lower_entity)
            .unwrap()
            .get_block(bottom.local_pos()),
        &air
    );
    spin(&mut app, |ecs| {
        !ecs.get::<SqliteWorld>(world).unwrap().contains_chunk(upper)
    });

    // History can restore a previously saved chunk after deletion commits,
    // even if creation has since been locked.
    app.world_mut()
        .get_mut::<SqliteWorld>(world)
        .unwrap()
        .set_chunks_locked(true)
        .unwrap();
    app.world_mut().get_mut::<EditQueue>(world).unwrap().undo();
    app.update();
    let mut queue = app.world_mut().get_mut::<EditQueue>(world).unwrap();
    assert!(matches!(queue.poll(), Some(EditEvent::Applied(..))));
    let undo = queue.poll();
    assert!(
        matches!(undo, Some(EditEvent::Undone(_, summary)) if summary.changed == 1),
        "{undo:?}"
    );
    let ecs = app.world();
    let restored = ecs.get::<BWorld>(world).unwrap().get_chunk(upper).unwrap();
    let chunk = ecs.get::<BChunk>(restored).unwrap();
    assert_eq!(chunk.get_block(dirt_pos), &dirt);
    let actor = chunk.get_fixed_actor(LocalPos::new(1, 0, 2)).unwrap();
    assert_eq!(ecs.get::<ActorUuid>(actor), Some(&uuid));
    assert_eq!(ecs.get::<Health>(actor).unwrap().0, 42);
    saved(&mut app);
    assert!(file_ref(&app).contains_chunk(upper));
    let db = rusqlite::Connection::open(&path).unwrap();
    assert!(actor_row_exists(&db, uuid));

    drop(db);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn writing_over_a_fixed_actor_deletes_it_and_clears_its_footprint() {
    let (dir, path) = temp_world("overwrite-actor");
    let mut app = application(true);
    let ecs = app.world_mut();
    let server = ecs.resource::<AssetServer>();
    let air: Handle<Block> = server.load("terrain/blocks/air.block");
    let dirt: Handle<Block> = server.load("terrain/blocks/dirt.block");
    let world = ecs.spawn(BWorld::default()).id();
    for pos in [ChunkPos::default(), ChunkPos::new(0, 1, 0)] {
        ecs.spawn((ChildOf(world), BChunk::new(pos, air.clone())));
    }
    // The door's top cell is in the chunk above its anchor.
    let (bottom, top) = (BlockPos::new(1, 15, 2), BlockPos::new(1, 16, 2));
    let door = place_door(&mut app, world, bottom, air.clone());
    let door_uuid = *app.world().get::<ActorUuid>(door).unwrap();
    open(&mut app, &path, world, air.clone());
    saved(&mut app);
    let db = rusqlite::Connection::open(&path).unwrap();
    assert!(actor_row_exists(&db, door_uuid));

    app.world_mut()
        .run_system_once_with(
            move |In((world, dirt)): In<(Entity, Handle<Block>)>,
                  worlds: Query<&BWorld>,
                  mut chunks: BChunkWriter| {
                chunks.set_block(worlds.get(world).unwrap(), top, &dirt);
            },
            (world, dirt.clone()),
        )
        .unwrap();
    wait_for(&mut app, "actor row deleted", || {
        !actor_row_exists(&db, door_uuid)
    });
    assert!(app.world().get_entity(door).is_err());
    let block_at = |app: &App, pos: BlockPos| {
        let chunk = app
            .world()
            .get::<BWorld>(world)
            .unwrap()
            .get_chunk(pos.chunk_pos())
            .unwrap();
        let chunk = app.world().get::<BChunk>(chunk).unwrap();
        (
            chunk.get_block(pos.local_pos()).clone(),
            chunk.get_fixed_actor(pos.local_pos()),
        )
    };
    assert_eq!(block_at(&app, top), (dirt, None));
    assert_eq!(block_at(&app, bottom), (air, None));

    drop(db);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn chunk_index_tracks_open_saves_and_deletions() {
    let (dir, path) = temp_world("index");
    let mut app = application(true);
    let ecs = app.world_mut();
    let air: Handle<Block> = ecs
        .resource::<AssetServer>()
        .load("terrain/blocks/air.block");
    let world = ecs.spawn(BWorld::default()).id();
    open(&mut app, &path, world, air.clone());
    assert_eq!(chunk_positions(&app), []);

    let a = ChunkPos::new(-1, 0, 2);
    let b = ChunkPos::new(3, -4, 0);
    for pos in [a, b] {
        app.world_mut()
            .spawn((ChildOf(world), BChunk::new(pos, air.clone())));
    }
    app.update();
    assert_eq!(chunk_positions(&app), [], "unsaved chunks are not indexed");
    saved(&mut app);
    assert_eq!(chunk_positions(&app), [a, b]);
    assert_eq!(file_ref(&app).chunk_positions().len(), 2);
    drop(app);

    let mut app = application(true);
    let ecs = app.world_mut();
    let air: Handle<Block> = ecs
        .resource::<AssetServer>()
        .load("terrain/blocks/air.block");
    let world = ecs.spawn(BWorld::default()).id();
    open(&mut app, &path, world, air);
    assert_eq!(chunk_positions(&app), [a, b]);
    let chunk = load(&mut app, b).unwrap();
    delete(&mut app, chunk);
    let start = Instant::now();
    while file_ref(&app).contains_chunk(b) {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "chunk stayed indexed"
        );
        app.update();
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(chunk_positions(&app), [a]);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

fn closed(app: &mut App, request: RequestId) -> Result<(), WorldFileError> {
    match event(app) {
        WorldFileEvent::Closed(id, result) if id == request => result,
        other => panic!("unexpected close event: {other:?}"),
    }
}

#[test]
fn close_waits_saves_unloads_and_releases_the_file() {
    let (dir, path) = temp_world("close");
    let wal = dir.join("world.sqlite-wal");
    let mut app = application(true);
    let ecs = app.world_mut();
    let server = ecs.resource::<AssetServer>();
    let air: Handle<Block> = server.load("terrain/blocks/air.block");
    let dirt: Handle<Block> = server.load("terrain/blocks/dirt.block");
    let proto = server.load("placement/actors/proto.actor");
    let world = ecs.spawn(BWorld::default()).id();
    let pos = ChunkPos::default();
    let chunk = ecs
        .spawn((ChildOf(world), BChunk::new(pos, air.clone())))
        .id();
    let actor = ecs.spawn((ChildOf(world), ActorInstance(proto))).id();
    open(&mut app, &path, world, air.clone());
    saved(&mut app);

    // With auto-save, closing saves pending edits first. Requests queued
    // before the close finish first; those after it fail.
    let cell = LocalPos::new(4, 5, 6);
    app.world_mut()
        .run_system_once(move |mut chunks: BChunkWriter| {
            chunks.chunk_mut(chunk).unwrap().set_block(cell, &dirt);
        })
        .unwrap();
    app.world_mut().get_mut::<Health>(actor).unwrap().0 = 7;
    let mut file = file_mut(&mut app);
    file.set_auto_save(Some(AutoSave {
        delay: Duration::from_secs(3600),
        max_delay: Duration::from_secs(3600),
        max_batch_size: NonZeroUsize::new(16).unwrap(),
    }));
    let save = file.save_actors();
    let close = file.close();
    let late = file.load(pos);
    assert!(file.is_open());
    save_result(&mut app, save).unwrap();
    closed(&mut app, close).unwrap();
    match event(&mut app) {
        WorldFileEvent::Loaded(id, Err(WorldFileError::NotOpen)) if id == late => {}
        other => panic!("unexpected event after close: {other:?}"),
    }
    assert!(!file_ref(&app).is_open());
    assert!(app.world().get_entity(chunk).is_err());
    assert!(app.world().get_entity(actor).is_err());
    assert!(app.world().get_entity(world).is_ok());
    assert!(
        !wal.exists(),
        "the last connection closed and removed the WAL"
    );
    app.world_mut().entity_mut(world).remove::<SqliteWorld>();

    // Reopen: the edits were saved. Without auto-save, closing discards
    // unsaved edits and keeps the saved rows.
    open(&mut app, &path, world, air.clone());
    let chunk = load(&mut app, pos).unwrap();
    let ecs = app.world_mut();
    assert_eq!(
        ecs.get::<BChunk>(chunk)
            .unwrap()
            .get_block(cell)
            .path()
            .unwrap()
            .path()
            .to_str(),
        Some("terrain/blocks/dirt.block")
    );
    let mut actors = ecs.query_filtered::<&Health, With<ActorInstance>>();
    assert_eq!(actors.single(ecs).unwrap().0, 7);
    app.world_mut()
        .run_system_once(move |mut chunks: BChunkWriter| {
            chunks.chunk_mut(chunk).unwrap().set_block(cell, &air);
        })
        .unwrap();
    let (capture, _logs) = capture_warnings();
    let close = file_mut(&mut app).close();
    closed(&mut app, close).unwrap();
    let messages = String::from_utf8_lossy(&capture.0.lock().unwrap()).into_owned();
    assert!(
        messages.contains("Discarding unsaved changes"),
        "{messages}"
    );
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(count_rows(&db, "SELECT count(*) FROM actors"), 1);
    drop(db);

    // Closing twice fails; closing a world that failed to open succeeds.
    let again = file_mut(&mut app).close();
    assert!(matches!(
        closed(&mut app, again),
        Err(WorldFileError::NotOpen)
    ));
    let missing = dir.join("missing.sqlite");
    app.world_mut()
        .entity_mut(world)
        .insert(SqliteWorld::open_existing(&missing, PackLoadOptions::default()).unwrap());
    assert!(matches!(event(&mut app), WorldFileEvent::Opened(Err(_))));
    let close = file_mut(&mut app).close();
    closed(&mut app, close).unwrap();

    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn close_waits_for_loads_in_flight() {
    let (dir, path) = temp_world("close-load");
    let mut app = application(true);
    let ecs = app.world_mut();
    let air: Handle<Block> = ecs
        .resource::<AssetServer>()
        .load("terrain/blocks/air.block");
    let world = ecs.spawn(BWorld::default()).id();
    let pos = ChunkPos::new(2, 0, 0);
    let chunk = ecs
        .spawn((ChildOf(world), BChunk::new(pos, air.clone())))
        .id();
    open(&mut app, &path, world, air);
    saved(&mut app);
    app.world_mut().despawn(chunk);
    app.update();

    let mut file = file_mut(&mut app);
    let load_request = file.load(pos);
    let close = file.close();
    let loaded = match event(&mut app) {
        WorldFileEvent::Loaded(id, result) if id == load_request => result.unwrap(),
        other => panic!("expected the load first: {other:?}"),
    };
    closed(&mut app, close).unwrap();
    assert!(app.world().get_entity(loaded).is_err());

    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn built_in_air_is_the_default_and_round_trips() {
    let (dir, path) = temp_world("air");
    let mut app = application(true);
    let ecs = app.world_mut();
    let dirt: Handle<Block> = ecs
        .resource::<AssetServer>()
        .load("terrain/blocks/dirt.block");
    let air = ecs.resource::<BuiltinContent>().air().clone();
    spin(&mut app, |ecs| {
        ecs.resource::<bones_cubed::world::pack::ContentRegistry>()
            .contains_pack("bones3")
    });
    let ecs = app.world_mut();
    let world = ecs.spawn(BWorld::default()).id();
    let pos = ChunkPos::default();
    let cell = LocalPos::new(3, 3, 3);
    let mut chunk = BChunk::new(pos, air.clone());
    chunk.set_block_unchecked(cell, &dirt);
    ecs.spawn((ChildOf(world), chunk));
    app.world_mut()
        .entity_mut(world)
        .insert(SqliteWorld::open(&path).unwrap());
    assert!(matches!(event(&mut app), WorldFileEvent::Opened(Ok(()))));
    saved(&mut app);
    let db = rusqlite::Connection::open(&path).unwrap();
    let version: String = db
        .query_row(
            "SELECT version FROM pack_manifest WHERE name = 'bones3'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(version, "1.0.0");
    let air_id: i64 = db
        .query_row(
            "SELECT count(*) FROM block_types WHERE content_id = '<block:bones3:air>'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(air_id, 1);
    drop(db);
    drop(app);

    let mut app = application(true);
    let world = app.world_mut().spawn(BWorld::default()).id();
    app.world_mut()
        .entity_mut(world)
        .insert(SqliteWorld::open(&path).unwrap());
    assert!(matches!(event(&mut app), WorldFileEvent::Opened(Ok(()))));
    let chunk = load(&mut app, pos).unwrap();
    let ecs = app.world();
    let chunk = ecs.get::<BChunk>(chunk).unwrap();
    let air = ecs.resource::<BuiltinContent>().air();
    assert_eq!(chunk.get_block(LocalPos::new(0, 0, 0)), air);
    assert_ne!(chunk.get_block(cell), air);

    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn writes_already_sent_commit_after_the_file_is_dropped() {
    let (dir, path) = temp_world("drop");
    let mut app = application(true);
    let ecs = app.world_mut();
    let server = ecs.resource::<AssetServer>();
    let air: Handle<Block> = server.load("terrain/blocks/air.block");
    let proto = server.load("placement/actors/proto.actor");
    let world = ecs.spawn(BWorld::default()).id();
    for x in 0 .. 8 {
        ecs.spawn((
            ChildOf(world),
            BChunk::new(ChunkPos::new(x, 0, 0), air.clone()),
        ));
    }
    for _ in 0 .. 8 {
        ecs.spawn((ChildOf(world), ActorInstance(proto.clone())));
    }
    open(&mut app, &path, world, air);

    // Send several transactions to the writer, then drop the file at once.
    let mut file = file_mut(&mut app);
    for x in 0 .. 8 {
        file.save_chunks([ChunkPos::new(x, 0, 0)]);
    }
    file.save_actors();
    app.update();
    app.world_mut().despawn(world);
    let db = rusqlite::Connection::open(&path).unwrap();
    let start = Instant::now();
    while count_rows(&db, "SELECT count(*) FROM chunks") < 8
        || count_rows(&db, "SELECT count(*) FROM actors") < 8
    {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "queued writes were lost"
        );
        thread::sleep(Duration::from_millis(2));
    }

    drop(db);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn chunk_writer_marks_only_real_edits_unsaved_and_saves_report_progress() {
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
    assert!(!file_ref(&app).has_unsaved_changes(), "chunks use Unsaved");

    // A save is reported as in progress from the request until its result.
    assert!(!file_ref(&app).is_saving());
    let request = file_mut(&mut app).save_world();
    assert!(file_ref(&app).is_saving());
    save_result(&mut app, request).unwrap();
    assert!(!file_ref(&app).is_saving());
    assert!(app.world().get::<Unsaved>(chunk).is_none());

    // Settings and deletions wait in the file until the next save.
    file_mut(&mut app).set_chunks_locked(true).unwrap();
    assert!(file_ref(&app).has_unsaved_changes());
    saved(&mut app);
    assert!(!file_ref(&app).has_unsaved_changes());
    app.world_mut().entity_mut(chunk).insert(MarkedForDeletion);
    app.world_mut().despawn(chunk);
    assert!(file_ref(&app).has_unsaved_changes());
    saved(&mut app);
    assert!(!file_ref(&app).has_unsaved_changes());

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

    file_mut(&mut app).set_auto_save(Some(AutoSave {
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
    file_mut(&mut app).set_auto_save(Some(AutoSave {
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
        let mut file = file_mut(&mut app);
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
    legacy_sqlite::downgrade_to_v7(&legacy);
    legacy
        .execute_batch(
            "DROP TABLE content_manifest;
         DROP TABLE pack_manifest;
         DROP TABLE world_settings;
         ALTER TABLE chunks DROP COLUMN block_states;
         ALTER TABLE chunks DROP COLUMN compositions;
         ALTER TABLE actors DROP COLUMN fixed_turn;
         ALTER TABLE actors DROP COLUMN logical_x;
         ALTER TABLE actors DROP COLUMN logical_y;
         ALTER TABLE actors DROP COLUMN logical_z;
         ALTER TABLE meta ADD COLUMN required_packs TEXT NOT NULL DEFAULT '[]';
         UPDATE meta SET format_version = 1, required_packs = '[\"terrain\",\"placement\"]';
         PRAGMA user_version = 1;",
        )
        .unwrap();
    assert_eq!(
        legacy
            .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
            .unwrap(),
        1
    );
    let mut migrated =
        open_manifest(&legacy_path, "1.0.0", false, PackLoadOptions::default()).unwrap();
    assert_eq!(chunk_positions(&migrated), [pos]);
    load(&mut migrated, pos).unwrap();
    let migrated_version: i64 = legacy
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(migrated_version, 8);
    let previous_version: Option<String> = legacy
        .query_row(
            "SELECT version FROM pack_manifest WHERE name = 'terrain'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(previous_version, None);
    let save = file_mut(&mut migrated).save_chunks([pos]);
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

#[test]
fn chunk_data_round_trips_and_is_deleted_with_the_chunk() {
    let (dir, path) = temp_world("chunk-data");
    let mut app = application(true);
    let ecs = app.world_mut();
    let air: Handle<Block> = ecs
        .resource::<AssetServer>()
        .load("terrain/blocks/air.block");
    let world = ecs.spawn(BWorld::default()).id();
    open(&mut app, &path, world, air.clone());
    let pos = ChunkPos::new(-3, 1, 7);
    let chunk = app
        .world_mut()
        .spawn((ChildOf(world), BChunk::new(pos, air.clone())))
        .id();
    app.update();
    saved(&mut app);
    assert!(app.world().get::<Unsaved>(chunk).is_none());

    // Adding data marks the chunk unsaved.
    app.world_mut()
        .entity_mut(chunk)
        .insert(ChunkData::from_iter([
            ("game.fog", vec![1, 2, 3]),
            ("game.flag", vec![]),
        ]));
    app.update();
    assert!(app.world().get::<Unsaved>(chunk).is_some());
    saved(&mut app);
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(count_rows(&db, "SELECT count(*) FROM chunk_data"), 2);

    {
        let mut data = app.world_mut().get_mut::<ChunkData>(chunk).unwrap();
        data.remove("game.flag");
        data.insert("game.fog", [9]);
    }
    app.update();
    saved(&mut app);
    let rows: Vec<(String, Vec<u8>)> = db
        .prepare("SELECT key, value FROM chunk_data")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(rows, [("game.fog".to_owned(), vec![9])]);

    // Saving the chunk again without changes writes nothing.
    db.execute_batch(
        "CREATE TRIGGER no_data_writes BEFORE UPDATE ON chunk_data
         BEGIN SELECT RAISE(ABORT, 'unchanged chunk data'); END;
         CREATE TRIGGER no_chunk_writes BEFORE UPDATE ON chunks
         BEGIN SELECT RAISE(ABORT, 'unchanged chunk'); END;",
    )
    .unwrap();
    let request = file_mut(&mut app).save_chunks([pos]);
    save_result(&mut app, request).unwrap();
    db.execute_batch("DROP TRIGGER no_data_writes; DROP TRIGGER no_chunk_writes;")
        .unwrap();

    unload(&mut app, pos);
    let chunk = load(&mut app, pos).unwrap();
    let data = app.world().get::<ChunkData>(chunk).unwrap();
    assert_eq!(data.iter().collect::<Vec<_>>(), [("game.fog", &[9][..])]);

    delete(&mut app, chunk);
    wait_for(&mut app, "chunk deletion", || {
        count_rows(&db, "SELECT count(*) FROM chunks") == 0
    });
    assert_eq!(count_rows(&db, "SELECT count(*) FROM chunk_data"), 0);
    drop(db);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn version_7_worlds_migrate_to_rowid_tables() {
    let (dir, path) = temp_world("migrate-v7");
    let mut app = application(true);
    let ecs = app.world_mut();
    let server = ecs.resource::<AssetServer>();
    let air: Handle<Block> = server.load("terrain/blocks/air.block");
    let dirt: Handle<Block> = server.load("terrain/blocks/dirt.block");
    let proto = server.load("placement/actors/proto.actor");
    let world = ecs.spawn(BWorld::default()).id();
    let positions = [
        ChunkPos::new(-1, 0, 0),
        ChunkPos::new(0, 0, 0),
        ChunkPos::new(5, -2, -9),
    ];
    for pos in positions {
        let mut chunk = BChunk::new(pos, air.clone());
        chunk.set_block_unchecked(LocalPos::new(1, 2, 3), &dirt);
        ecs.spawn((ChildOf(world), chunk));
    }
    ecs.spawn((ChildOf(world), ActorInstance(proto.clone())));
    ecs.spawn((
        ChildOf(world),
        ActorInstance(proto),
        Transform::from_xyz(-4.5, 1.0, 0.5),
    ));
    open(&mut app, &path, world, air);
    app.update();
    saved(&mut app);
    drop(app);

    let db = rusqlite::Connection::open(&path).unwrap();
    let actors_before: Vec<(Vec<u8>, String)> = db
        .prepare("SELECT uuid, state FROM actors ORDER BY uuid")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(actors_before.len(), 2);
    legacy_sqlite::downgrade_to_v7(&db);
    drop(db);

    let mut app = application(true);
    let ecs = app.world_mut();
    let server = ecs.resource::<AssetServer>();
    let air: Handle<Block> = server.load("terrain/blocks/air.block");
    let dirt: Handle<Block> = server.load("terrain/blocks/dirt.block");
    let world = ecs.spawn(BWorld::default()).id();
    open(&mut app, &path, world, air);
    let mut sorted = positions;
    sorted.sort_by_key(|pos| pos.to_array());
    assert_eq!(chunk_positions(&app), sorted);
    for pos in positions {
        let chunk = load(&mut app, pos).unwrap();
        let chunk = app.world().get::<BChunk>(chunk).unwrap();
        assert_eq!(chunk.get_block(LocalPos::new(1, 2, 3)), &dirt);
    }
    settle(&mut app);
    let mut actors = app
        .world_mut()
        .query_filtered::<&ActorUuid, With<ActorInstance>>();
    assert_eq!(actors.iter(app.world()).count(), 2);

    let db = rusqlite::Connection::open(&path).unwrap();
    let version: (i64, i64) = db
        .query_row(
            "SELECT format_version, (SELECT user_version FROM pragma_user_version) FROM meta",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(version, (8, 8));
    assert_eq!(
        count_rows(
            &db,
            "SELECT count(*) FROM sqlite_schema WHERE sql LIKE '%WITHOUT ROWID%'
             AND name IN ('chunks', 'actors', 'chunk_data')"
        ),
        0
    );
    let actors_after: Vec<(Vec<u8>, String)> = db
        .prepare("SELECT uuid, state FROM actors ORDER BY uuid")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(actors_after, actors_before);
    drop(db);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(feature = "sqlite-raw")]
#[test]
fn raw_sql_runs_on_the_writer_in_order() {
    let (dir, path) = temp_world("raw");
    let mut app = application(true);
    let ecs = app.world_mut();
    let air: Handle<Block> = ecs
        .resource::<AssetServer>()
        .load("terrain/blocks/air.block");
    let world = ecs.spawn(BWorld::default()).id();
    open(&mut app, &path, world, air.clone());
    let pos = ChunkPos::new(2, 0, -2);
    app.world_mut()
        .spawn((ChildOf(world), BChunk::new(pos, air)));
    app.update();

    // Queued after the save, so the chunk row exists for the foreign key.
    let save = file_mut(&mut app).save_world();
    let key = bones_cubed::sqlite::chunk_key(pos).unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    let raw = file_mut(&mut app).execute_raw(move |tx| {
        tx.execute_batch(
            "CREATE TABLE game_markers (
                 chunk INTEGER NOT NULL REFERENCES chunks(id) ON DELETE CASCADE,
                 label TEXT NOT NULL
             );",
        )?;
        tx.execute("INSERT INTO game_markers VALUES (?1, 'camp')", [key])?;
        let count: i64 = tx.query_row("SELECT count(*) FROM game_markers", [], |row| row.get(0))?;
        sender.send(count).unwrap();
        Ok(())
    });
    save_result(&mut app, save).unwrap();
    match event(&mut app) {
        WorldFileEvent::Raw(id, result) if id == raw => result.unwrap(),
        other => panic!("unexpected raw event: {other:?}"),
    }
    assert_eq!(receiver.recv().unwrap(), 1);

    // A failing closure rolls back and reports the error.
    let failing = file_mut(&mut app).execute_raw(|tx| {
        tx.execute("INSERT INTO game_markers VALUES (12345, 'nowhere')", [])?;
        Ok(())
    });
    match event(&mut app) {
        WorldFileEvent::Raw(id, Err(WorldFileError::Sql(_))) if id == failing => {}
        other => panic!("unexpected raw event: {other:?}"),
    }
    assert!(bones_cubed::sqlite::raw::schema().contains("CREATE TABLE chunks"));
    assert_eq!(bones_cubed::sqlite::raw::FORMAT_VERSION, 8);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}
