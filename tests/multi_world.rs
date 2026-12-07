//! Several worlds in one app: a ground world and an airship world that is
//! rotated 45 degrees and offset by fractions of a block. Actors and blocks
//! use temporary data-only definitions that reuse the sample models.

use std::f32::consts::FRAC_PI_4;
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
use bevy::transform::TransformPlugin;
use bones_cubed::BonesCubedPlugin;
use bones_cubed::actor::asset::Actor;
use bones_cubed::actor::scene::ActorInstance;
use bones_cubed::actor::{
    ActorState,
    ActorUuid,
    ActorVariety,
    RegisterActorStateExt,
    RegisterActorVarietyExt,
};
use bones_cubed::block::asset::Block;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::fixed_actor::FixedActorTypes;
use bones_cubed::world::pack::Pack;
use bones_cubed::world::param::{BChunkReader, BChunkWriter};
use bones_cubed::world::pos::{BlockPos, ChunkPos};
use bones_cubed::world::world::BWorld;
use serde::{Deserialize, Serialize};

#[derive(Clone, Component, Default, Serialize, Deserialize, ActorState)]
#[actor_state(name = "health")]
struct Health(u32);

#[derive(Resource)]
struct Packs(Vec<Handle<Pack>>);

/// Data-only actor definitions for the scene. They reuse the sample models.
const ACTORS: [(&str, &str); 6] = [
    (
        "crew",
        r#"Actor(name: "Crew", model: "<model:placement:proto>", variety: "living")"#,
    ),
    (
        "animal",
        r#"Actor(name: "Animal", model: "<model:placement:proto>", variety: "living")"#,
    ),
    (
        "wheel",
        r#"Actor(name: "Steering wheel", model: "<model:placement:sign1>", variety: "fixture", fixed: true, size: [1, 1, 1])"#,
    ),
    (
        "house",
        r#"Actor(name: "House", model: "<model:placement:door1>", variety: "fixture", fixed: true, size: [3, 3, 3])"#,
    ),
    (
        "door",
        r#"Actor(name: "Door", model: "<model:placement:door1>", variety: "fixture", fixed: true, size: [1, 2, 1])"#,
    ),
    (
        "sign",
        r#"Actor(name: "Sign", model: "<model:placement:sign1>", variety: "fixture", fixed: true, size: [1, 1, 1])"#,
    ),
];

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
    for pack in ["assets/terrain", "assets/placement"] {
        insert_asset_directory(&root, Path::new(pack));
    }
    let placement = include_str!("../assets/placement/placement.pack").replace(
        "        \"<actor:placement:proto>\",\n",
        "        \"<actor:placement:proto>\",\n        \"<actor:placement:crew>\",\n        \
         \"<actor:placement:animal>\",\n        \"<actor:placement:wheel>\",\n        \
         \"<actor:placement:house>\",\n",
    );
    root.insert_asset_text(Path::new("placement/placement.pack"), &placement);
    for (name, text) in ACTORS {
        root.insert_asset_text(Path::new(&format!("placement/actors/{name}.actor")), text);
    }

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
        // Gizmo systems need it. The editor turns the feature on in
        // workspace builds.
        #[cfg(feature = "gizmos")]
        bevy::gizmos::GizmoPlugin,
        BonesCubedPlugin,
        #[cfg(feature = "sqlite")]
        bones_cubed::sqlite::SqliteWorldPlugin,
    ));
    #[cfg(feature = "render")]
    app.init_asset::<StandardMaterial>()
        .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
        .init_resource::<RayMap>()
        .add_message::<PointerHits>();
    app.register_actor_state::<Health>()
        .register_actor_variety(ActorVariety::new("living").with(Health(10)))
        .register_actor_variety(ActorVariety::new("fixture").with(Health(100)));

    let server = app.world().resource::<AssetServer>();
    let handles = vec![
        server.load("terrain/terrain.pack"),
        server.load("placement/placement.pack"),
    ];
    app.insert_resource(Packs(handles));
    spin(&mut app, "packs loaded", |ecs| {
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
    app
}

fn spin(app: &mut App, what: &str, condition: impl Fn(&mut World) -> bool) {
    let start = Instant::now();
    loop {
        app.update();
        if condition(app.world_mut()) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out: {what}"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

/// The airship's pose: 45 degrees about +Y, offset by fractions of a block.
fn airship_pose() -> Transform {
    Transform::from_xyz(100.25, 64.5, -30.75).with_rotation(Quat::from_rotation_y(FRAC_PI_4))
}

struct SceneAssets {
    air: Handle<Block>,
    dirt: Handle<Block>,
    crew: Handle<Actor>,
    animal: Handle<Actor>,
    wheel: Handle<Actor>,
    house: Handle<Actor>,
    door: Handle<Actor>,
}

impl SceneAssets {
    fn load(app: &App) -> Self {
        let server = app.world().resource::<AssetServer>();
        Self {
            air: server.load("terrain/blocks/air.block"),
            dirt: server.load("terrain/blocks/dirt.block"),
            crew: server.load("placement/actors/crew.actor"),
            animal: server.load("placement/actors/animal.actor"),
            wheel: server.load("placement/actors/wheel.actor"),
            house: server.load("placement/actors/house.actor"),
            door: server.load("placement/actors/door.actor"),
        }
    }
}

/// The entities of both worlds. The airship and the ground share chunk and
/// block positions, so any leak between the worlds shows up.
struct Scene {
    ground: Entity,
    airship: Entity,
    /// Animals on the ground: one in the origin chunk, one in its east
    /// neighbour.
    animals: [Entity; 2],
    house: Entity,
    door: Entity,
    /// Crew on the airship: one parented to the world, one to its chunk.
    crew: [Entity; 2],
    wheel: Entity,
}

fn origin() -> ChunkPos {
    ChunkPos::new(0, 0, 0)
}
fn east() -> ChunkPos {
    ChunkPos::new(1, 0, 0)
}
fn above() -> ChunkPos {
    ChunkPos::new(0, 1, 0)
}
fn house_anchor() -> BlockPos {
    BlockPos::new(2, 1, 2)
}
/// The door crosses from the origin chunk into the chunk above it.
fn door_anchor() -> BlockPos {
    BlockPos::new(8, 15, 8)
}
/// The same block as the house anchor, in the airship's own grid.
fn wheel_anchor() -> BlockPos {
    house_anchor()
}

fn place_fixed(
    app: &mut App,
    world: Entity,
    actor: Handle<Actor>,
    size: UVec3,
    anchor: BlockPos,
    air: Handle<Block>,
) -> Entity {
    let ecs = app.world_mut();
    let marker = ecs.resource_scope(|ecs, mut types: Mut<FixedActorTypes>| {
        types.register_sized(
            &mut ecs.resource_mut::<Assets<Block>>(),
            actor,
            "Fixed",
            size,
        )
    });
    ecs.run_system_once_with(
        move |In((world, anchor, marker, air)): In<(
            Entity,
            BlockPos,
            Handle<Block>,
            Handle<Block>,
        )>,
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
        (world, anchor, marker, air),
    )
    .unwrap()
    .expect("the footprint is free")
}

fn spawn_scene(app: &mut App, assets: &SceneAssets) -> Scene {
    let ecs = app.world_mut();
    let ground = ecs.spawn(BWorld::default()).id();
    let airship = ecs.spawn((BWorld::default(), airship_pose())).id();
    for pos in [origin(), east(), above()] {
        ecs.spawn((ChildOf(ground), BChunk::new(pos, assets.air.clone())));
    }
    let deck = ecs
        .spawn((ChildOf(airship), BChunk::new(origin(), assets.air.clone())))
        .id();
    let animals = [Vec3::new(8.5, 1.0, 12.25), Vec3::new(20.75, 1.0, 3.5)].map(|at| {
        ecs.spawn((
            ChildOf(ground),
            ActorInstance(assets.animal.clone()),
            Transform::from_translation(at),
        ))
        .id()
    });
    let crew = [
        ecs.spawn((
            ChildOf(airship),
            ActorInstance(assets.crew.clone()),
            Transform::from_xyz(8.5, 1.0, 6.5),
        ))
        .id(),
        ecs.spawn((
            ChildOf(deck),
            ActorInstance(assets.crew.clone()),
            Transform::from_xyz(3.25, 1.0, 12.75).with_rotation(Quat::from_rotation_y(1.0)),
        ))
        .id(),
    ];
    let house = place_fixed(
        app,
        ground,
        assets.house.clone(),
        UVec3::splat(3),
        house_anchor(),
        assets.air.clone(),
    );
    let door = place_fixed(
        app,
        ground,
        assets.door.clone(),
        UVec3::new(1, 2, 1),
        door_anchor(),
        assets.air.clone(),
    );
    let wheel = place_fixed(
        app,
        airship,
        assets.wheel.clone(),
        UVec3::ONE,
        wheel_anchor(),
        assets.air.clone(),
    );
    // Let fixed actors and transforms settle.
    for _ in 0 .. 3 {
        app.update();
    }
    Scene {
        ground,
        airship,
        animals,
        house,
        door,
        crew,
        wheel,
    }
}

fn global(app: &App, entity: Entity) -> GlobalTransform {
    *app.world().get::<GlobalTransform>(entity).unwrap()
}

/// The transform of an entity relative to the world that owns it, found by
/// walking up its parents to the `BWorld`.
fn world_local(app: &App, entity: Entity) -> Transform {
    let ecs = app.world();
    let mut transform = *ecs.get::<Transform>(entity).unwrap();
    let mut parent = ecs.get::<ChildOf>(entity).unwrap().parent();
    while ecs.get::<BWorld>(parent).is_none() {
        transform = *ecs.get::<Transform>(parent).unwrap() * transform;
        parent = ecs.get::<ChildOf>(parent).unwrap().parent();
    }
    transform
}

fn assert_near(actual: Vec3, expected: Vec3, what: &str) {
    assert!(
        actual.abs_diff_eq(expected, 1e-4),
        "{what}: expected {expected}, got {actual}"
    );
}

fn same_rotation(a: Quat, b: Quat) -> bool {
    a.dot(b).abs() > 1.0 - 1e-6
}

/// Every actor's global pose is its world's pose times its pose in that world.
fn assert_placed_in(app: &App, world_pose: Transform, entity: Entity, what: &str) {
    let expected = world_pose * world_local(app, entity);
    let actual = global(app, entity).compute_transform();
    assert_near(actual.translation, expected.translation, what);
    assert!(
        same_rotation(actual.rotation, expected.rotation),
        "{what}: rotation {:?} != {:?}",
        actual.rotation,
        expected.rotation
    );
}

fn block_at(app: &mut App, world: Entity, pos: BlockPos) -> Option<Handle<Block>> {
    app.world_mut()
        .run_system_once(move |worlds: Query<&BWorld>, chunks: BChunkReader| {
            chunks.get_block(worlds.get(world).unwrap(), pos).cloned()
        })
        .unwrap()
}

fn set_block(app: &mut App, world: Entity, pos: BlockPos, block: Handle<Block>) {
    app.world_mut()
        .run_system_once(move |worlds: Query<&BWorld>, mut chunks: BChunkWriter| {
            chunks
                .set_block(worlds.get(world).unwrap(), pos, &block)
                .unwrap();
        })
        .unwrap();
}

#[test]
fn worlds_share_positions_without_sharing_chunks_blocks_or_actors() {
    let mut app = application();
    let assets = SceneAssets::load(&app);
    let scene = spawn_scene(&mut app, &assets);
    let ecs = app.world();
    let ground = ecs.get::<BWorld>(scene.ground).unwrap();
    let airship = ecs.get::<BWorld>(scene.airship).unwrap();

    // The same chunk position exists in both worlds without replacing either.
    let ground_origin = ground.get_chunk(origin()).unwrap();
    let deck = airship.get_chunk(origin()).unwrap();
    assert_ne!(ground_origin, deck);
    assert!(airship.get_chunk(east()).is_none());
    assert_eq!(ecs.get::<ChildOf>(deck).unwrap().parent(), scene.airship);

    // The house and the wheel are anchored at the same block position, each
    // in its own world.
    let ground_chunk = ecs.get::<BChunk>(ground_origin).unwrap();
    let deck_chunk = ecs.get::<BChunk>(deck).unwrap();
    assert_eq!(
        ground_chunk.get_fixed_actor(house_anchor().local_pos()),
        Some(scene.house)
    );
    assert_eq!(
        deck_chunk.get_fixed_actor(wheel_anchor().local_pos()),
        Some(scene.wheel)
    );
    let door_top = BlockPos::new(door_anchor().x, door_anchor().y + 1, door_anchor().z);
    let above = ground.get_chunk(above()).unwrap();
    assert_eq!(
        ecs.get::<BChunk>(above)
            .unwrap()
            .get_fixed_actor(door_top.local_pos()),
        Some(scene.door)
    );
    for entity in [scene.house, scene.door, scene.wheel] {
        assert!(
            ecs.get::<Health>(entity).is_some(),
            "fixed actors get their variety"
        );
    }

    // Editing a block in one world leaves the same position in the other
    // world alone.
    let cell = BlockPos::new(9, 3, 9);
    set_block(&mut app, scene.airship, cell, assets.dirt.clone());
    assert_eq!(
        block_at(&mut app, scene.airship, cell),
        Some(assets.dirt.clone())
    );
    assert_eq!(
        block_at(&mut app, scene.ground, cell),
        Some(assets.air.clone())
    );
    // A block the airship does not have is missing, even where the ground
    // has a chunk.
    assert_eq!(
        block_at(&mut app, scene.airship, BlockPos::new(20, 1, 3)),
        None
    );

    // A fixed actor can be placed on the airship where the ground already
    // has one.
    let second_wheel = place_fixed(
        &mut app,
        scene.airship,
        assets.wheel.clone(),
        UVec3::ONE,
        door_anchor(),
        assets.air.clone(),
    );
    assert_ne!(second_wheel, scene.door);
}

#[test]
fn actors_follow_their_own_world_pose() {
    let mut app = application();
    let assets = SceneAssets::load(&app);
    let scene = spawn_scene(&mut app, &assets);

    for (index, &crew) in scene.crew.iter().enumerate() {
        assert_placed_in(&app, airship_pose(), crew, &format!("crew {index}"));
    }
    assert_placed_in(&app, airship_pose(), scene.wheel, "wheel");
    for (index, &animal) in scene.animals.iter().enumerate() {
        assert_placed_in(
            &app,
            Transform::IDENTITY,
            animal,
            &format!("animal {index}"),
        );
    }
    assert_placed_in(&app, Transform::IDENTITY, scene.house, "house");
    assert_placed_in(&app, Transform::IDENTITY, scene.door, "door");

    // A spot check with numbers worked out by hand: the crew member at
    // (8.5, 1, 6.5) on the deck, turned 45 degrees and offset.
    let half = FRAC_PI_4.cos();
    let expected = Vec3::new(
        100.25 + (8.5 + 6.5) * half,
        65.5,
        -30.75 + (6.5 - 8.5) * half,
    );
    assert_near(
        global(&app, scene.crew[0]).translation(),
        expected,
        "crew 0 by hand",
    );
    assert!(
        expected.fract() != Vec3::ZERO,
        "the airship is off the ground's block grid"
    );

    // Moving the airship moves everything on it and nothing on the ground.
    let animals_before = scene.animals.map(|animal| global(&app, animal));
    let moved = Transform::from_xyz(-40.125, 80.0, 12.875)
        .with_rotation(Quat::from_rotation_y(FRAC_PI_4 * 3.0) * Quat::from_rotation_x(0.1));
    *app.world_mut().get_mut::<Transform>(scene.airship).unwrap() = moved;
    app.update();
    for (index, &crew) in scene.crew.iter().enumerate() {
        assert_placed_in(&app, moved, crew, &format!("crew {index} after moving"));
    }
    assert_placed_in(&app, moved, scene.wheel, "wheel after moving");
    for (animal, before) in scene.animals.iter().zip(animals_before) {
        assert_eq!(global(&app, *animal), before);
    }
}

#[test]
fn despawning_the_ground_leaves_the_airship() {
    let mut app = application();
    let assets = SceneAssets::load(&app);
    let scene = spawn_scene(&mut app, &assets);

    app.world_mut().despawn(scene.ground);
    app.update();
    let ecs = app.world();
    for entity in [scene.ground, scene.house, scene.door]
        .into_iter()
        .chain(scene.animals)
    {
        assert!(ecs.get_entity(entity).is_err());
    }
    for entity in [scene.airship, scene.wheel].into_iter().chain(scene.crew) {
        assert!(ecs.get_entity(entity).is_ok());
    }
    let airship = ecs.get::<BWorld>(scene.airship).unwrap();
    let deck = airship.get_chunk(origin()).unwrap();
    assert_eq!(
        ecs.get::<BChunk>(deck)
            .unwrap()
            .get_fixed_actor(wheel_anchor().local_pos()),
        Some(scene.wheel)
    );
    assert_placed_in(
        &app,
        airship_pose(),
        scene.crew[1],
        "crew after the ground despawns",
    );

    // The airship can still be edited.
    let cell = BlockPos::new(1, 1, 1);
    set_block(&mut app, scene.airship, cell, assets.dirt.clone());
    assert_eq!(block_at(&mut app, scene.airship, cell), Some(assets.dirt));
}

#[cfg(feature = "sqlite")]
mod sqlite {
    use bones_cubed::sqlite::{RequestId, SqliteWorld, WorldFileError, WorldFileEvent};
    use bones_cubed::world::deletion::MarkedForDeletion;

    use super::*;

    /// Polls one world's file until it reports an event.
    fn event(app: &mut App, world: Entity) -> WorldFileEvent {
        let start = Instant::now();
        loop {
            app.update();
            let mut file = app.world_mut().get_mut::<SqliteWorld>(world).unwrap();
            if let Some(event) = file.poll() {
                return event;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "no world-file event"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn file(app: &mut App, world: Entity) -> Mut<'_, SqliteWorld> {
        app.world_mut().get_mut::<SqliteWorld>(world).unwrap()
    }

    fn open(app: &mut App, world: Entity, path: &Path) {
        app.world_mut()
            .entity_mut(world)
            .insert(SqliteWorld::open(path).unwrap());
        match event(app, world) {
            WorldFileEvent::Opened(result) => result.unwrap(),
            other => panic!("expected the world to open: {other:?}"),
        }
    }

    fn expect_saved(app: &mut App, world: Entity, request: RequestId) {
        match event(app, world) {
            WorldFileEvent::Saved(id, result) if id == request => result.unwrap(),
            other => panic!("unexpected save event: {other:?}"),
        }
    }

    fn save_all(app: &mut App, world: Entity) {
        let mut file = file(app, world);
        let chunks = file.save_world();
        let actors = file.save_actors();
        expect_saved(app, world, chunks);
        expect_saved(app, world, actors);
    }

    fn load(app: &mut App, world: Entity, pos: ChunkPos) -> Result<Entity, WorldFileError> {
        let request = file(app, world).load(pos);
        match event(app, world) {
            WorldFileEvent::Loaded(id, result) if id == request => result,
            other => panic!("unexpected load event: {other:?}"),
        }
    }

    fn unload(app: &mut App, world: Entity, pos: ChunkPos) {
        let request = file(app, world).unload(pos);
        match event(app, world) {
            WorldFileEvent::Unloaded(id, result) if id == request => result.unwrap(),
            other => panic!("unexpected unload event: {other:?}"),
        }
    }

    fn count(db: &rusqlite::Connection, table: &str) -> i64 {
        db.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
    }

    fn actor_ids(db: &rusqlite::Connection) -> Vec<String> {
        let mut statement = db
            .prepare("SELECT content_id FROM actors ORDER BY content_id")
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn saved_translation(db: &rusqlite::Connection, uuid: ActorUuid) -> Vec3 {
        let pose: Vec<u8> = db
            .query_row(
                "SELECT transform FROM actors WHERE uuid = ?1",
                [*uuid.0.as_bytes()],
                |row| row.get(0),
            )
            .unwrap();
        let float =
            |index: usize| f32::from_le_bytes(pose[index * 4 .. index * 4 + 4].try_into().unwrap());
        Vec3::new(float(0), float(1), float(2))
    }

    fn uuid(app: &App, entity: Entity) -> ActorUuid {
        *app.world().get::<ActorUuid>(entity).unwrap()
    }

    fn find_actor(app: &mut App, uuid: ActorUuid) -> Option<Entity> {
        let ecs = app.world_mut();
        let mut actors = ecs.query::<(Entity, &ActorUuid)>();
        actors
            .iter(ecs)
            .find(|(_, id)| **id == uuid)
            .map(|(entity, _)| entity)
    }

    struct Files {
        dir: std::path::PathBuf,
        ground: std::path::PathBuf,
        airship: std::path::PathBuf,
    }

    impl Files {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("bones-cubed-multi-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&dir).unwrap();
            Self {
                ground: dir.join("ground.sqlite"),
                airship: dir.join("airship.sqlite"),
                dir,
            }
        }
    }

    impl Drop for Files {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn each_world_saves_to_its_own_file_in_world_coordinates() {
        let files = Files::new();
        let mut app = application();
        let assets = SceneAssets::load(&app);
        let scene = spawn_scene(&mut app, &assets);
        open(&mut app, scene.ground, &files.ground);
        open(&mut app, scene.airship, &files.airship);
        save_all(&mut app, scene.ground);
        save_all(&mut app, scene.airship);

        let ground = rusqlite::Connection::open(&files.ground).unwrap();
        let airship = rusqlite::Connection::open(&files.airship).unwrap();
        assert_eq!(count(&ground, "chunks"), 3);
        assert_eq!(count(&airship, "chunks"), 1);
        assert_eq!(
            actor_ids(&ground),
            [
                "<actor:placement:animal>",
                "<actor:placement:animal>",
                "<actor:placement:door>",
                "<actor:placement:house>",
            ]
        );
        assert_eq!(
            actor_ids(&airship),
            [
                "<actor:placement:crew>",
                "<actor:placement:crew>",
                "<actor:placement:wheel>",
            ]
        );
        // Positions are saved relative to the airship, not to the ground.
        assert_near(
            saved_translation(&airship, uuid(&app, scene.crew[0])),
            Vec3::new(8.5, 1.0, 6.5),
            "crew 0 saved",
        );
        assert_near(
            saved_translation(&airship, uuid(&app, scene.crew[1])),
            Vec3::new(3.25, 1.0, 12.75),
            "crew 1 saved",
        );
        assert_near(
            saved_translation(&ground, uuid(&app, scene.animals[1])),
            Vec3::new(20.75, 1.0, 3.5),
            "animal 1 saved",
        );

        // Moving the airship changes no saved position.
        *app.world_mut().get_mut::<Transform>(scene.airship).unwrap() =
            Transform::from_xyz(5.5, 6.25, 7.0).with_rotation(Quat::from_rotation_y(2.0));
        app.update();
        app.update();
        for entity in scene.crew.into_iter().chain([scene.wheel]) {
            assert!(
                app.world()
                    .get::<bones_cubed::sqlite::Unsaved>(entity)
                    .is_none(),
                "moving the airship does not modify its actors"
            );
        }
    }

    #[test]
    fn airship_actors_unload_and_reload_independently() {
        let files = Files::new();
        let mut app = application();
        let assets = SceneAssets::load(&app);
        let scene = spawn_scene(&mut app, &assets);
        open(&mut app, scene.ground, &files.ground);
        open(&mut app, scene.airship, &files.airship);
        app.world_mut().get_mut::<Health>(scene.crew[1]).unwrap().0 = 3;
        save_all(&mut app, scene.ground);
        save_all(&mut app, scene.airship);
        let crew_uuids = scene.crew.map(|crew| uuid(&app, crew));
        let wheel_uuid = uuid(&app, scene.wheel);
        let crew_local = scene.crew.map(|crew| world_local(&app, crew));

        // Unload the airship's deck. The ground chunk at the same position
        // and everything on it stay loaded.
        unload(&mut app, scene.airship, origin());
        let ecs = app.world();
        for entity in scene.crew.into_iter().chain([scene.wheel]) {
            assert!(ecs.get_entity(entity).is_err());
        }
        for entity in [scene.house, scene.door].into_iter().chain(scene.animals) {
            assert!(ecs.get_entity(entity).is_ok());
        }
        assert!(
            ecs.get::<BWorld>(scene.airship)
                .unwrap()
                .get_chunk(origin())
                .is_none()
        );
        assert!(
            ecs.get::<BWorld>(scene.ground)
                .unwrap()
                .get_chunk(origin())
                .is_some()
        );

        // Turn the airship while the deck is unloaded, then load it again.
        let turned = Transform::from_xyz(-7.75, 70.125, 3.5)
            .with_rotation(Quat::from_rotation_y(-FRAC_PI_4));
        *app.world_mut().get_mut::<Transform>(scene.airship).unwrap() = turned;
        load(&mut app, scene.airship, origin()).unwrap();
        spin(&mut app, "wheel restored", |ecs| {
            let mut actors = ecs.query::<&ActorUuid>();
            actors.iter(ecs).any(|id| *id == wheel_uuid)
        });
        app.update();

        for (index, uuid) in crew_uuids.into_iter().enumerate() {
            let crew = find_actor(&mut app, uuid).expect("crew restored");
            let local = world_local(&app, crew);
            assert_near(
                local.translation,
                crew_local[index].translation,
                "crew position",
            );
            assert!(same_rotation(local.rotation, crew_local[index].rotation));
            assert_placed_in(&app, turned, crew, &format!("crew {index} reloaded"));
        }
        let crew = find_actor(&mut app, crew_uuids[1]).unwrap();
        assert_eq!(app.world().get::<Health>(crew).unwrap().0, 3);
        let wheel = find_actor(&mut app, wheel_uuid).unwrap();
        assert_placed_in(&app, turned, wheel, "wheel reloaded");
        let ecs = app.world();
        let deck = ecs
            .get::<BWorld>(scene.airship)
            .unwrap()
            .get_chunk(origin())
            .unwrap();
        assert_eq!(
            ecs.get::<BChunk>(deck)
                .unwrap()
                .get_fixed_actor(wheel_anchor().local_pos()),
            Some(wheel)
        );
        // The ground's house is still where it was, in the ground's grid.
        let ground_origin = ecs
            .get::<BWorld>(scene.ground)
            .unwrap()
            .get_chunk(origin())
            .unwrap();
        assert_eq!(
            ecs.get::<BChunk>(ground_origin)
                .unwrap()
                .get_fixed_actor(house_anchor().local_pos()),
            Some(scene.house)
        );
    }

    fn close(app: &mut App, world: Entity) {
        let request = file(app, world).close();
        match event(app, world) {
            WorldFileEvent::Closed(id, result) if id == request => result.unwrap(),
            other => panic!("unexpected close event: {other:?}"),
        }
        app.world_mut().entity_mut(world).remove::<SqliteWorld>();
    }

    #[test]
    fn closing_or_despawning_the_ground_leaves_the_airship_open() {
        let files = Files::new();
        let mut app = application();
        let assets = SceneAssets::load(&app);
        let scene = spawn_scene(&mut app, &assets);
        open(&mut app, scene.ground, &files.ground);
        open(&mut app, scene.airship, &files.airship);
        save_all(&mut app, scene.ground);
        save_all(&mut app, scene.airship);
        let animal_uuids = scene.animals.map(|animal| uuid(&app, animal));
        let house_uuid = uuid(&app, scene.house);
        let door_uuid = uuid(&app, scene.door);

        close(&mut app, scene.ground);
        let ecs = app.world();
        for entity in [scene.house, scene.door].into_iter().chain(scene.animals) {
            assert!(ecs.get_entity(entity).is_err());
        }
        assert!(
            ecs.get::<BWorld>(scene.ground)
                .unwrap()
                .get_chunk(origin())
                .is_none()
        );
        for entity in [scene.wheel].into_iter().chain(scene.crew) {
            assert!(ecs.get_entity(entity).is_ok());
        }
        assert!(
            app.world()
                .get::<SqliteWorld>(scene.airship)
                .unwrap()
                .is_open()
        );

        // The airship keeps saving while the ground is closed.
        app.world_mut().get_mut::<Health>(scene.crew[0]).unwrap().0 = 1;
        app.world_mut().get_mut::<Health>(scene.wheel).unwrap().0 = 2;
        let request = file(&mut app, scene.airship).save_actors();
        expect_saved(&mut app, scene.airship, request);

        // Reopen the ground into the same world entity and load it back.
        open(&mut app, scene.ground, &files.ground);
        for pos in [origin(), east(), above()] {
            load(&mut app, scene.ground, pos).unwrap();
        }
        spin(&mut app, "ground fixed actors restored", |ecs| {
            let mut actors = ecs.query::<&ActorUuid>();
            let ids: Vec<_> = actors.iter(ecs).copied().collect();
            ids.contains(&house_uuid) && ids.contains(&door_uuid)
        });
        for uuid in animal_uuids {
            let animal = find_actor(&mut app, uuid).expect("animal restored");
            assert_placed_in(&app, Transform::IDENTITY, animal, "animal reloaded");
        }
        assert!(app.world().get_entity(scene.crew[0]).is_ok());
        assert_eq!(app.world().get::<Health>(scene.crew[0]).unwrap().0, 1);

        // Despawning the whole ground world also leaves the airship running.
        app.world_mut().despawn(scene.ground);
        app.world_mut().get_mut::<Health>(scene.crew[0]).unwrap().0 = 4;
        let request = file(&mut app, scene.airship).save_actors();
        expect_saved(&mut app, scene.airship, request);
        let airship = rusqlite::Connection::open(&files.airship).unwrap();
        let health: i64 = airship
            .query_row(
                "SELECT json_extract(state, '$.health') FROM actors WHERE uuid = ?1",
                [*uuid(&app, scene.crew[0]).0.as_bytes()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(health, 4);
        let ground = rusqlite::Connection::open(&files.ground).unwrap();
        assert_eq!(
            count(&ground, "actors"),
            4,
            "despawning the ground kept its rows"
        );
    }

    #[test]
    fn deleting_on_the_airship_leaves_the_ground_alone() {
        let files = Files::new();
        let mut app = application();
        let assets = SceneAssets::load(&app);
        let scene = spawn_scene(&mut app, &assets);
        open(&mut app, scene.ground, &files.ground);
        open(&mut app, scene.airship, &files.airship);
        save_all(&mut app, scene.ground);
        save_all(&mut app, scene.airship);
        let ground = rusqlite::Connection::open(&files.ground).unwrap();
        let airship = rusqlite::Connection::open(&files.airship).unwrap();

        // Delete one crew member and the deck chunk with everything on it.
        let crew = scene.crew[0];
        app.world_mut().entity_mut(crew).insert(MarkedForDeletion);
        app.world_mut().despawn(crew);
        let deck = app
            .world()
            .get::<BWorld>(scene.airship)
            .unwrap()
            .get_chunk(origin())
            .unwrap();
        app.world_mut().entity_mut(deck).insert(MarkedForDeletion);
        app.world_mut().despawn(deck);
        let start = Instant::now();
        // The chunk index changes once the ECS applies the committed deletion.
        while count(&airship, "chunks") > 0
            || count(&airship, "actors") > 0
            || app
                .world()
                .get::<SqliteWorld>(scene.airship)
                .unwrap()
                .contains_chunk(origin())
        {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "airship rows remain"
            );
            app.update();
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(count(&ground, "chunks"), 3);
        assert_eq!(count(&ground, "actors"), 4);
        assert!(
            !app.world()
                .get::<SqliteWorld>(scene.airship)
                .unwrap()
                .contains_chunk(origin())
        );
        assert!(
            app.world()
                .get::<SqliteWorld>(scene.ground)
                .unwrap()
                .contains_chunk(origin())
        );
        let ecs = app.world();
        for entity in [scene.house, scene.door].into_iter().chain(scene.animals) {
            assert!(ecs.get_entity(entity).is_ok());
        }
    }
}
