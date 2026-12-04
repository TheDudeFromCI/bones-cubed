#![cfg(feature = "sqlite")]

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use bevy::asset::AssetPlugin;
use bevy::asset::io::memory::{Dir, MemoryAssetReader};
use bevy::asset::io::{AssetSourceBuilder, AssetSourceId};
use bevy::ecs::system::RunSystemOnce;
#[cfg(feature = "render")]
use bevy::image::{CompressedImageFormats, ImageLoader, ImagePlugin};
#[cfg(feature = "render")]
use bevy::mesh::MeshPlugin;
#[cfg(feature = "render")]
use bevy::picking::backend::{PointerHits, ray::RayMap};
use bevy::prelude::*;
use bones_cubed::BonesCubedPlugin;
use bones_cubed::actor::scene::ActorInstance;
use bones_cubed::actor::{
    ActorState, ActorUuid, ActorVariety, RegisterActorStateExt, RegisterActorVarietyExt,
};
use bones_cubed::block::asset::Block;
use bones_cubed::sqlite::{
    SqliteWorld,
    SqliteWorldPlugin,
    Unsaved,
    WorldFileError,
    WorldFileEvent,
    RequestId,
    copy_world,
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
            root.insert_asset(path.strip_prefix("assets").unwrap(), std::fs::read(&path).unwrap());
        }
    }
}

fn application(load_packs: bool) -> App {
    let root = Dir::default();
    for pack in ["assets/terrain", "assets/placement"] {
        insert_asset_directory(&root, Path::new(pack));
    }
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
    app.insert_resource(SqliteWorld::open(path, parent, air).unwrap());
    let WorldFileEvent::Opened(result) = event(app) else {
        panic!("expected open completion");
    };
    result.unwrap();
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
            Legacy(7),
        ))
        .id();
    let moving_uuid = *ecs.get::<ActorUuid>(moving).unwrap();
    open(&mut app, &path, parent, air);
    app.world_mut().get_mut::<Health>(moving).unwrap().0 = 42;
    app.world_mut().get_mut::<Health>(fixed).unwrap().0 = 43;
    saved(&mut app);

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

    let mut missing = application(false);
    let parent = missing.world_mut().spawn(BWorld::default()).id();
    open(&mut missing, &copied, parent, Handle::default());
    assert!(matches!(
        load(&mut missing, lower),
        Err(WorldFileError::MissingPack(_))
    ));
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
    let request = app.world_mut().resource_mut::<SqliteWorld>().save_chunks([lower]);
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
    assert!(ecs.get::<Legacy>(restored).is_none());
    assert_eq!(ecs.get::<Health>(fixed).unwrap().0, 43);
    assert!(ecs.get::<Unsaved>(base_entity).is_none());
    assert!(ecs.get::<Unsaved>(top).is_none());
    assert!(ecs.get::<Unsaved>(fixed).is_none());
    assert!(ecs.get::<Unsaved>(restored).is_none());
    ecs.get_mut::<Energy>(restored).unwrap().0 = 78;
    saved(&mut app);

    let db = rusqlite::Connection::open(&copied).unwrap();
    let state: String = db
        .query_row(
            "SELECT state FROM actors WHERE uuid = ?1",
            [*moving_uuid.0.as_bytes()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&state).unwrap(),
        serde_json::json!({"health": 42, "legacy": 7, "energy": 78})
    );
    db.execute_batch("CREATE TRIGGER fail_actor_update BEFORE UPDATE ON actors
        BEGIN SELECT RAISE(ABORT, 'save failed'); END;").unwrap();
    app.world_mut().get_mut::<Health>(restored).unwrap().0 = 12;
    let request = app.world_mut().resource_mut::<SqliteWorld>().save_actors();
    assert!(save_result(&mut app, request).is_err());
    assert!(app.world().get::<Unsaved>(restored).is_some());
    db.execute_batch("DROP TRIGGER fail_actor_update;").unwrap();
    saved(&mut app);
    assert!(app.world().get::<Unsaved>(restored).is_none());

    assert!(matches!(load(&mut app, upper), Err(WorldFileError::AlreadyLoaded(pos)) if pos == upper));
    app.world_mut().get_mut::<Health>(fixed).unwrap().0 = 88;
    app.world_mut().get_mut::<Health>(restored).unwrap().0 = 89;
    unload(&mut app, upper);
    assert!(app.world().get_entity(top).is_err());
    assert!(app.world().get_entity(restored).is_err());
    assert!(app.world().get_entity(fixed).is_err());
    assert!(
        app.world().get::<BChunk>(base_entity).unwrap()
            .get_fixed_actor(anchor.local_pos()).is_none()
    );
    let reloaded_top = load(&mut app, upper).unwrap();
    let ecs = app.world_mut();
    let fixed = ecs.get::<BChunk>(reloaded_top).unwrap().get_fixed_actor(border).unwrap();
    assert_eq!(ecs.get::<ActorUuid>(fixed), Some(&fixed_uuid));
    assert_eq!(ecs.get::<Health>(fixed).unwrap().0, 43);
    let mut actors = ecs.query_filtered::<(Entity, &ActorUuid), With<ActorInstance>>();
    let live: Vec<_> = actors.iter(ecs).map(|(entity, uuid)| (entity, *uuid)).collect();
    assert_eq!(live.len(), 2);
    let restored = live.iter().find(|(_, uuid)| *uuid == moving_uuid).unwrap().0;
    assert_eq!(ecs.get::<Health>(restored).unwrap().0, 12);
    saved(&mut app);

    app.world_mut().despawn(restored);
    let start = Instant::now();
    loop {
        app.update();
        let count: i64 = db.query_row("SELECT count(*) FROM actors", [], |row| row.get(0)).unwrap();
        if count == 1 {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "despawned actor row was not deleted");
        thread::sleep(Duration::from_millis(2));
    }
    drop(db);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}
