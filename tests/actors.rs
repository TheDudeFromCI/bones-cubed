use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use bevy::asset::io::memory::{Dir, MemoryAssetReader};
use bevy::asset::io::{AssetSourceBuilder, AssetSourceId};
use bevy::asset::{AssetPlugin, LoadState, LoadedUntypedAsset};
use bevy::ecs::system::RunSystemOnce;
#[cfg(feature = "render")]
use bevy::image::{CompressedImageFormats, ImageLoader};
#[cfg(feature = "render")]
use bevy::mesh::skinning::SkinnedMesh;
#[cfg(feature = "render")]
use bevy::mesh::{MeshPlugin, VertexAttributeValues};
#[cfg(feature = "render")]
use bevy::picking::{backend::PointerHits, backend::ray::RayMap};
use bevy::prelude::*;
#[cfg(feature = "render")]
use bevy::time::TimeUpdateStrategy;
use bones_cubed::BonesCubedPlugin;
#[cfg(feature = "render")]
use bones_cubed::actor::ActorPlugin;
#[cfg(feature = "render")]
use bones_cubed::actor::anim::ActorAnimation;
use bones_cubed::actor::asset::Actor;
use bones_cubed::actor::blockbench::BlockbenchModel;
use bones_cubed::actor::scene::ActorInstance;
#[cfg(feature = "render")]
use bones_cubed::actor::scene::{
    ActorAppearance,
    ActorBoneEdit,
    ActorTextureOverlay,
    BoneEditMode,
};
use bones_cubed::actor::{ActorVariety, RegisterActorVarietyExt};
use bones_cubed::block::asset::Block;
use bones_cubed::common::ContentId;
#[cfg(feature = "render")]
use bones_cubed::tileset::material::DefaultTilesetMaterial;
use bones_cubed::tileset::material::Tileset;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::fixed_actor::{FixedActor, FixedActorTypes};
#[cfg(feature = "render")]
use bones_cubed::world::logical_pos::LogicalPos;
#[cfg(feature = "render")]
use bones_cubed::world::movement::{ActorArrived, ActorMovement, MoveActorTo};
use bones_cubed::world::pack::{ContentRegistry, Pack, PlacementEntry};
use bones_cubed::world::param::BChunkWriter;
use bones_cubed::world::pos::LocalPos;
use bones_cubed::world::world::BWorld;

#[derive(Clone, Component)]
struct Movement(u32);

#[derive(Clone, Component)]
struct Living;

#[test]
fn registry_requires_compatible_acyclic_pack_dependencies() {
    let root = Dir::default();
    let fixtures = [
        ("base", "1.2.3", r#"{}"#, true),
        ("compatible", "1.0.0", r#"{"base": "1.1.99"}"#, true),
        ("patch", "1.0.0", r#"{"base": "1.2.0"}"#, true),
        ("missing", "1.0.0", r#"{"absent": "1.0.0"}"#, false),
        ("transitive", "1.0.0", r#"{"missing": "1.0.0"}"#, false),
        ("major", "1.0.0", r#"{"base": "2.0.0"}"#, false),
        ("minor", "1.0.0", r#"{"base": "1.3.0"}"#, false),
        ("unstable", "0.2.3", r#"{}"#, true),
        (
            "unstable-compatible",
            "1.0.0",
            r#"{"unstable": "0.2.4"}"#,
            true,
        ),
        ("unstable-minor", "1.0.0", r#"{"unstable": "0.1.0"}"#, false),
        ("cycle-a", "1.0.0", r#"{"cycle-b": "1.0.0"}"#, false),
        ("cycle-b", "1.0.0", r#"{"cycle-a": "1.0.0"}"#, false),
    ];
    for (name, version, dependencies, _) in fixtures {
        root.insert_asset_text(
            Path::new(&format!("{name}/{name}.pack")),
            &format!(r#"Pack(name: "{name}", version: "{version}", dependencies: {dependencies})"#),
        );
    }

    let mut app = App::new();
    app.register_asset_source(
        AssetSourceId::Default,
        AssetSourceBuilder::new(move || Box::new(MemoryAssetReader { root: root.clone() })),
    )
    .add_plugins((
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
    ));
    #[cfg(feature = "gizmos")]
    app.init_asset::<bevy::gizmos::GizmoAsset>();
    #[cfg(feature = "render")]
    app.init_asset::<StandardMaterial>()
        .init_resource::<RayMap>()
        .add_message::<PointerHits>();
    let server = app.world().resource::<AssetServer>();
    let handles: Vec<Handle<Pack>> = fixtures
        .iter()
        .map(|(name, _, _, _)| server.load(format!("{name}/{name}.pack")))
        .collect();
    let start = Instant::now();
    loop {
        app.update();
        let server = app.world().resource::<AssetServer>();
        if handles
            .iter()
            .all(|handle| server.is_loaded_with_dependencies(handle.id()))
        {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(2));
    }

    let registry = app.world().resource::<ContentRegistry>();
    for (name, _, _, registered) in fixtures {
        assert_eq!(registry.contains_pack(name), registered, "{name}");
    }
    assert_eq!(registry.pack_version("base").unwrap().to_string(), "1.2.3");
}

#[derive(Clone, Default)]
struct VarietyErrors(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl<S: bevy::log::tracing::Subscriber> bevy::log::tracing_subscriber::Layer<S> for VarietyErrors {
    fn on_event(
        &self,
        event: &bevy::log::tracing::Event<'_>,
        _: bevy::log::tracing_subscriber::layer::Context<'_, S>,
    ) {
        use bevy::log::tracing::{Level, field};

        struct Message(Option<String>);
        impl field::Visit for Message {
            fn record_debug(&mut self, field: &field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 = Some(format!("{value:?}"));
                }
            }
        }
        if *event.metadata().level() == Level::ERROR {
            let mut message = Message(None);
            event.record(&mut message);
            if let Some(message) = message.0 {
                self.0.lock().unwrap().push(message);
            }
        }
    }
}

#[test]
fn pack_loads_its_assets_and_uses_actor_placement_flags() {
    let root = Dir::default();
    root.insert_asset_text(
        Path::new("test/test.pack"),
        r#"Pack(
            name: "test",
            version: "1.2.3",
            description: "Pack loading fixture",
            blocks: ["<block:test:air>"],
            actors: ["<actor:test:fixed>", "<actor:test:dynamic>", "<actor:test:default>"],
            tilesets: ["<tileset:test:test>"],
            assets: ["<texture:test:extra>", "<model:test:extra>", "<shader:test:extra>"],
        )"#,
    );
    let invalid_manifests = [
        (
            "missing/missing.pack",
            r#"Pack(name: "missing")"#,
            "version",
        ),
        (
            "invalid/invalid.pack",
            r#"Pack(name: "invalid", version: "1.2")"#,
            "invalid version",
        ),
        (
            "bad-dependency/bad-dependency.pack",
            r#"Pack(name: "bad-dependency", version: "1.0.0", dependencies: {"test": "1"})"#,
            "invalid version",
        ),
        (
            "wrong/wrong.pack",
            r#"Pack(name: "other", version: "1.0.0")"#,
            "must be valid and match its folder",
        ),
        (
            "nested/pack1/pack1.pack",
            r#"Pack(name: "pack1", version: "1.0.0")"#,
            "must be valid and match its folder",
        ),
        (
            "bad:name/bad.pack",
            r#"Pack(name: "bad:name", version: "1.0.0")"#,
            "must be valid and match its folder",
        ),
        (
            "bad<name/bad.pack",
            r#"Pack(name: "bad<name", version: "1.0.0")"#,
            "must be valid and match its folder",
        ),
        (
            "bad>name/bad.pack",
            r#"Pack(name: "bad>name", version: "1.0.0")"#,
            "must be valid and match its folder",
        ),
        (
            "foreign/foreign.pack",
            r#"Pack(name: "foreign", version: "1.0.0", blocks: ["<block:test:air>"])"#,
            "pack lists an asset outside its own folder: <block:test:air>",
        ),
        (
            "legacy/legacy.pack",
            r#"Pack(name: "legacy", version: "1.0.0", assets: ["textures/extra.jpg"])"#,
            "malformed content ID",
        ),
        (
            "kind/kind.pack",
            r#"Pack(name: "kind", version: "1.0.0", blocks: ["<tileset:kind:extra>"])"#,
            "expected a block content ID, got <tileset:kind:extra>",
        ),
    ];
    for (path, contents, _) in invalid_manifests {
        root.insert_asset_text(Path::new(path), contents);
    }
    root.insert_asset_text(
        Path::new("test/blocks/air.block"),
        r#"Block(name: "Air", model: Empty)"#,
    );
    for (path, definition) in [
        (
            "test/actors/fixed.actor",
            r#"Actor(
                name: "Fixed",
                variety: "npc",
                model: "<model:test:proto>",
                default_animation: "idle",
                fixed: true,
                size: [1, 2, 1],
                properties: { "interaction": "toggle" },
            )"#,
        ),
        (
            "test/actors/dynamic.actor",
            r#"Actor(model: "<model:test:proto>", variety: "npc", fixed: false, size: [2, 1, 3], face_shading: 0.5)"#,
        ),
        (
            "test/actors/default.actor",
            r#"Actor(model: "<model:test:proto>")"#,
        ),
        (
            "test/actors/missing-variety.actor",
            r#"Actor(model: "<model:test:proto>", variety: "missing")"#,
        ),
        (
            "test/actors/invalid.actor",
            r#"Actor(model: "<model:test:proto>", fixed: "true")"#,
        ),
        (
            "test/actors/zero-size.actor",
            r#"Actor(model: "<model:test:proto>", size: [1, 0, 1])"#,
        ),
        (
            "test/actors/short-size.actor",
            r#"Actor(model: "<model:test:proto>", size: [1, 2])"#,
        ),
        (
            "test/actors/negative-shading.actor",
            r#"Actor(model: "<model:test:proto>", face_shading: -1.0)"#,
        ),
    ] {
        root.insert_asset_text(Path::new(path), definition);
    }
    root.insert_asset(
        Path::new("test/models/proto.bbmodel"),
        include_bytes!("../assets/placement/models/proto.bbmodel").as_slice(),
    );
    root.insert_asset(
        Path::new("test/models/extra.bbmodel"),
        include_bytes!("../assets/placement/models/proto.bbmodel").as_slice(),
    );
    root.insert_asset_text(
        Path::new("test/shaders/extra.wesl"),
        "fn identity(value: f32) -> f32 { return value; }",
    );
    root.insert_asset_text(
        Path::new("test/tilesets/test.tiles"),
        r#"Tileset(name: "Test Tiles", size: 16, tiles: [(name: "dirt", texture: "<texture:test:extra>")])"#,
    );
    root.insert_asset(
        Path::new("test/textures/extra.png"),
        include_bytes!("../assets/terrain/textures/overworld/dirt.png").as_slice(),
    );

    let mut app = App::new();
    app.register_asset_source(
        AssetSourceId::Default,
        AssetSourceBuilder::new(move || Box::new(MemoryAssetReader { root: root.clone() })),
    )
    .add_plugins((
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
    ));
    #[cfg(feature = "gizmos")]
    app.init_asset::<bevy::gizmos::GizmoAsset>();
    #[cfg(feature = "render")]
    app.init_asset::<StandardMaterial>()
        .init_asset::<bevy::shader::Shader>()
        .init_asset_loader::<bevy::shader::ShaderLoader>()
        .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
        .init_resource::<RayMap>()
        .add_message::<PointerHits>();

    let server = app.world().resource::<AssetServer>();
    let pack: Handle<Pack> = server.load("test/test.pack");
    let missing_variety = server.load::<Actor>("test/actors/missing-variety.actor");
    let invalid: Handle<Actor> = server.load("test/actors/invalid.actor");
    let zero_size: Handle<Actor> = server.load("test/actors/zero-size.actor");
    let short_size: Handle<Actor> = server.load("test/actors/short-size.actor");
    let negative_shading: Handle<Actor> = server.load("test/actors/negative-shading.actor");
    let invalid_packs: Vec<_> = invalid_manifests
        .into_iter()
        .map(|(path, _, expected)| (server.load::<Pack>(path), path, expected))
        .collect();
    assert!(
        !app.world()
            .resource::<ContentRegistry>()
            .contains_pack("test")
    );
    let unlisted: Handle<BlockbenchModel> = server.load("test/models/proto.bbmodel");
    app.register_actor_variety(ActorVariety::new("living").with(Living).with(Movement(3)))
        .register_actor_variety(ActorVariety::new("mobile").extends("living"))
        .register_actor_variety(ActorVariety::new("npc").extends("mobile").with(Movement(8)));
    let start = Instant::now();
    let mut checked_first_loaded_frame = false;
    loop {
        app.update();
        let server = app.world().resource::<AssetServer>();
        let pack_loaded = server.is_loaded_with_dependencies(pack.id());
        if pack_loaded && !checked_first_loaded_frame {
            let registry = app.world().resource::<ContentRegistry>();
            for id in [
                "<block:test:air>",
                "<actor:test:fixed>",
                "<actor:test:dynamic>",
                "<actor:test:default>",
                "<tileset:test:test>",
                "<texture:test:extra>",
                "<model:test:extra>",
                "<shader:test:extra>",
            ] {
                assert!(registry.handle(&id.parse().unwrap()).is_some(), "{id}");
            }
            checked_first_loaded_frame = true;
        }
        if pack_loaded
            && server.is_loaded_with_dependencies(missing_variety.id())
            && [&invalid, &zero_size, &short_size, &negative_shading]
                .into_iter()
                .all(|handle| matches!(server.load_state(handle.id()), LoadState::Failed(_)))
            && invalid_packs
                .iter()
                .all(|(handle, _, _)| server.load_state(handle.id()).is_failed())
        {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "unexpected load states for pack and invalid actor: {:?}, {:?}",
            server.get_load_states(pack.id()),
            server.load_state(invalid.id()),
        );
        thread::sleep(Duration::from_millis(2));
    }

    let server = app.world().resource::<AssetServer>();
    for (handle, path, expected) in invalid_packs {
        let LoadState::Failed(error) = server.load_state(handle.id()) else {
            panic!("{path} should have failed");
        };
        assert!(error.to_string().contains(expected), "{path}: {error}");
    }

    let choices = app
        .world_mut()
        .resource_scope(|world, mut types: Mut<FixedActorTypes>| {
            world.resource_scope(|world, mut blocks: Mut<Assets<Block>>| {
                let pack = world.resource::<Assets<Pack>>().get(&pack).unwrap();
                pack.resolve_placement(world.resource::<Assets<Actor>>(), &mut blocks, &mut types)
                    .unwrap()
            })
        });
    let [
        PlacementEntry::Block(block),
        PlacementEntry::Block(marker),
        PlacementEntry::DynamicActor(dynamic_actor),
        PlacementEntry::DynamicActor(default_actor),
    ] = choices.as_slice()
    else {
        panic!("unexpected palette: {choices:?}");
    };
    let world = app.world();
    let pack = world.resource::<Assets<Pack>>().get(&pack).unwrap();
    assert_eq!(pack.name(), "test");
    assert_eq!(pack.version().to_string(), "1.2.3");
    assert_eq!(pack.description(), Some("Pack loading fixture"));
    let [tileset] = pack.tilesets() else {
        panic!("expected one tileset");
    };
    assert_eq!(
        world
            .resource::<Assets<Tileset>>()
            .get(tileset)
            .unwrap()
            .name(),
        "Test Tiles"
    );
    let [texture, model, shader] = pack.assets() else {
        panic!("expected three additional assets");
    };
    let extras = world.resource::<Assets<LoadedUntypedAsset>>();
    let texture = &extras.get(texture).unwrap().handle;
    let model = &extras.get(model).unwrap().handle;
    let shader = &extras.get(shader).unwrap().handle;
    #[cfg(feature = "render")]
    {
        let image = texture.clone().try_typed::<Image>().unwrap();
        assert!(world.resource::<Assets<Image>>().contains(&image));
    }
    let registry = world.resource::<ContentRegistry>();
    assert!(registry.contains_pack("test"));
    assert!(!registry.contains_pack("wrong"));
    for (value, asset) in [
        ("<block:test:air>", block.id().untyped()),
        ("<actor:test:dynamic>", dynamic_actor.id().untyped()),
        ("<tileset:test:test>", tileset.id().untyped()),
        ("<texture:test:extra>", texture.id()),
        ("<model:test:extra>", model.id()),
        ("<shader:test:extra>", shader.id()),
    ] {
        let id: ContentId = value.parse().unwrap();
        assert_eq!(registry.handle(&id).unwrap().id(), asset);
        assert_eq!(registry.id(asset), Some(&id));
    }
    assert!(registry.id(unlisted.id()).is_none());

    let blocks = world.resource::<Assets<Block>>();
    assert_eq!(blocks.get(block).unwrap().name(), "Air");
    assert_eq!(blocks.get(marker).unwrap().name(), "Fixed");
    let types = world.resource::<FixedActorTypes>();
    assert!(types.actor(block).is_none());
    let fixed_actor = types.actor(marker).unwrap().clone();
    let actors = world.resource::<Assets<Actor>>();
    let fixed_definition = actors.get(&fixed_actor).unwrap();
    assert!(fixed_definition.is_fixed());
    assert_eq!(fixed_definition.size(), UVec3::new(1, 2, 1));
    assert_eq!(types.size(marker), Some(fixed_definition.size()));
    assert_eq!(fixed_definition.model_path(), Some("<model:test:proto>"));
    assert_eq!(fixed_definition.get_default_animation(), Some("idle"));
    assert_eq!(fixed_definition.get_property("interaction"), Some("toggle"));
    assert_eq!(fixed_definition.get_property("fixed"), Some("true"));
    let dynamic_definition = actors.get(dynamic_actor).unwrap();
    assert!(!dynamic_definition.is_fixed());
    assert_eq!(dynamic_definition.size(), UVec3::new(2, 1, 3));
    assert_eq!(dynamic_definition.face_shading(), 0.5);
    let default_definition = actors.get(default_actor).unwrap();
    assert!(!default_definition.is_fixed());
    assert_eq!(default_definition.size(), UVec3::ONE);
    assert_eq!(default_definition.face_shading(), 1.0);

    let chunk = BChunk::new(default(), block.clone());
    let pos = LocalPos::new(7, 1, 7);
    let world_entity = app.world_mut().spawn(BWorld::default()).id();
    let chunk_entity = app.world_mut().spawn((ChildOf(world_entity), chunk)).id();
    let air = block.clone();
    let marker = marker.clone();
    app.world_mut()
        .run_system_once(move |mut chunks: BChunkWriter| {
            assert!(
                chunks
                    .chunk_mut(chunk_entity)
                    .unwrap()
                    .try_place_block(pos, &marker, &air)
            );
        })
        .unwrap();
    let dynamic = app
        .world_mut()
        .spawn(ActorInstance(dynamic_actor.clone()))
        .id();
    let no_variety = app
        .world_mut()
        .spawn(ActorInstance(default_actor.clone()))
        .id();
    let missing = app
        .world_mut()
        .spawn(ActorInstance(missing_variety.clone()))
        .id();
    let another_missing = app.world_mut().spawn(ActorInstance(missing_variety)).id();
    let errors = VarietyErrors::default();
    {
        use bevy::ecs::schedule::SingleThreadedExecutor;
        use bevy::log::tracing_subscriber::prelude::*;
        use bevy::log::{tracing, tracing_subscriber};
        app.edit_schedule(PreUpdate, |schedule| {
            schedule.set_executor(SingleThreadedExecutor::new());
        });
        app.edit_schedule(PostUpdate, |schedule| {
            schedule.set_executor(SingleThreadedExecutor::new());
        });
        let _guard =
            tracing::subscriber::set_default(tracing_subscriber::registry().with(errors.clone()));
        app.update();
    }
    let errors = errors.0.lock().unwrap();
    assert_eq!(
        errors
            .iter()
            .filter(
                |message| message.contains("unknown actor variety \"missing\"")
                    && message.contains("test/actors/missing-variety.actor")
            )
            .count(),
        1,
        "{errors:?}",
    );
    for entity in [no_variety, missing, another_missing] {
        assert!(app.world().get::<Movement>(entity).is_none());
        assert!(app.world().get::<Living>(entity).is_none());
    }
    assert_eq!(app.world().get::<Movement>(dynamic).unwrap().0, 8);
    assert!(app.world().get::<Living>(dynamic).is_some());

    let world = app.world();
    let fixed = world
        .get::<BChunk>(chunk_entity)
        .unwrap()
        .get_fixed_actor(pos)
        .unwrap();
    assert_eq!(world.get::<ActorInstance>(fixed).unwrap().0, fixed_actor);
    assert_eq!(world.get::<Movement>(fixed).unwrap().0, 8);
    assert!(world.get::<Living>(fixed).is_some());
    assert_eq!(world.get::<FixedActor>(fixed).unwrap().pos(), pos);
    assert_eq!(
        world
            .get::<BChunk>(chunk_entity)
            .unwrap()
            .get_fixed_actor(LocalPos::new(7, 2, 7)),
        Some(fixed)
    );
    assert!(world.get::<FixedActor>(dynamic).is_none());
}

#[cfg(feature = "render")]
#[test]
fn proto_shares_assets_and_blends_through_instance_edits() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: format!("{}/assets", env!("CARGO_MANIFEST_DIR")),
            ..default()
        },
        ImagePlugin::default(),
        MeshPlugin,
        ActorPlugin,
    ))
    .init_asset::<DefaultTilesetMaterial>()
    .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        50,
    )));
    let world = app.world_mut();
    let server = world.resource::<AssetServer>();
    let proto = server.load("placement/actors/proto.actor");
    let parts = server.load("placement/models/proto-parts.bbmodel");
    let overlay = ActorTextureOverlay {
        texture_slot: 0,
        image: server.load("placement/textures/proto-tattoo.png"),
    };
    let base = world.spawn(ActorInstance(proto.clone())).id();
    let tattoo = world
        .spawn((
            ActorInstance(proto.clone()),
            ActorAppearance {
                overlays: vec![overlay.clone()],
                ..default()
            },
        ))
        .id();
    let hat = world
        .spawn((
            ActorInstance(proto.clone()),
            ActorAppearance {
                overlays: vec![overlay],
                bone_edits: vec![ActorBoneEdit {
                    target: "head".into(),
                    model: parts.clone(),
                    source_group: "hat".into(),
                    mode: BoneEditMode::Extend,
                    offset: Transform::IDENTITY,
                }],
            },
        ))
        .id();
    let mut walk = ActorAnimation::default();
    walk.play("walk").repeat();
    let robot = world
        .spawn((
            ActorInstance(proto.clone()),
            walk,
            ActorAppearance {
                bone_edits: vec![ActorBoneEdit {
                    target: "right arm".into(),
                    model: parts,
                    source_group: "right arm".into(),
                    mode: BoneEditMode::Replace,
                    offset: Transform::IDENTITY,
                }],
                ..default()
            },
        ))
        .id();

    let start = Instant::now();
    let actors = [base, tattoo, hat, robot];
    let roots = loop {
        app.update();
        if let Some(roots) = actors
            .map(|entity| render_root(app.world(), entity))
            .into_iter()
            .collect::<Option<Vec<_>>>()
        {
            break roots;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "actor assets did not finish loading"
        );
        thread::sleep(Duration::from_millis(2));
    };
    let [base_root, tattoo_root, hat_root, robot_root] = roots.as_slice() else {
        unreachable!()
    };
    let world = app.world();
    let models = world.resource::<Assets<BlockbenchModel>>();
    let model = models
        .get(
            world
                .resource::<Assets<Actor>>()
                .get(&proto)
                .unwrap()
                .model(),
        )
        .unwrap();
    assert_eq!(
        model
            .clips()
            .iter()
            .map(|clip| clip.name())
            .collect::<Vec<_>>(),
        ["idle", "walk"]
    );
    let neck_index = model
        .joints()
        .iter()
        .position(|joint| joint.name == "neck")
        .unwrap();
    let mut pose = Vec::new();
    assert!(model.sample_animation("walk", 0.0, &mut pose));
    let rotation = pose[neck_index].rotation;
    model.sample_animation("walk", 0.125, &mut pose);
    assert!(!rotation.abs_diff_eq(pose[neck_index].rotation, 1e-3));

    let mesh_at = |root| world.get::<Mesh3d>(root).unwrap().0.id();
    assert_eq!(mesh_at(*base_root), mesh_at(*tattoo_root));
    assert_ne!(mesh_at(*base_root), mesh_at(*hat_root));
    assert_ne!(mesh_at(*robot_root), mesh_at(*hat_root));
    let atlas_at = |root| {
        let material = &world
            .get::<MeshMaterial3d<DefaultTilesetMaterial>>(root)
            .unwrap()
            .0;
        world
            .resource::<Assets<DefaultTilesetMaterial>>()
            .get(material)
            .unwrap()
            .texture()
            .id()
    };
    let images = world.resource::<Assets<Image>>();
    let base_atlas = images.get(atlas_at(*base_root)).unwrap();
    let tattoo_atlas = images.get(atlas_at(*tattoo_root)).unwrap();
    assert_eq!(base_atlas.size(), tattoo_atlas.size());
    assert_ne!(base_atlas.data, tattoo_atlas.data);

    let skin = world.get::<SkinnedMesh>(*robot_root).unwrap();
    let forearms = skin
        .joints
        .iter()
        .enumerate()
        .filter_map(|(index, &entity)| {
            (world.get::<Name>(entity).unwrap().as_str() == "right forearm")
                .then_some((index, entity))
        })
        .collect::<Vec<_>>();
    assert_eq!(forearms.len(), 2);
    let mesh = world
        .resource::<Assets<Mesh>>()
        .get(mesh_at(*robot_root))
        .unwrap();
    let Some(VertexAttributeValues::Uint16x4(indices)) =
        mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX)
    else {
        panic!("actor mesh is missing its joint indices");
    };
    assert!(
        !indices
            .iter()
            .any(|index| usize::from(index[0]) == forearms[0].0)
    );
    assert!(
        indices
            .iter()
            .any(|index| usize::from(index[0]) == forearms[1].0)
    );
    assert_eq!(
        world.get::<ActorAnimation>(robot).unwrap().playing(),
        "walk"
    );

    let head_joint = named_joint(world, *base_root, "neck");
    let before = world.get::<Transform>(head_joint).unwrap().rotation;
    app.world_mut()
        .get_mut::<ActorAnimation>(base)
        .unwrap()
        .play("walk")
        .repeat()
        .transition_time(Duration::from_millis(400));
    app.update();
    let rotation_at_neck = |app: &App| app.world().get::<Transform>(head_joint).unwrap().rotation;
    assert!(rotation_at_neck(&app).abs_diff_eq(before, 1e-5));
    app.update();
    let midway = rotation_at_neck(&app);
    app.world_mut()
        .get_mut::<ActorAnimation>(base)
        .unwrap()
        .play("idle")
        .repeat()
        .transition_time(Duration::from_millis(400));
    app.update();
    assert!(rotation_at_neck(&app).abs_diff_eq(midway, 1e-5));
    assert_eq!(
        app.world().get::<ActorAnimation>(base).unwrap().playing(),
        "idle"
    );

    let former_robot = *robot_root;
    app.world_mut()
        .entity_mut(robot)
        .remove::<ActorAppearance>();
    app.update();
    let world = app.world();
    assert!(world.get_entity(former_robot).is_err());
    let updated_robot = render_root(world, robot).unwrap();
    assert_eq!(
        world.get::<Mesh3d>(updated_robot),
        world.get::<Mesh3d>(*base_root)
    );
    assert_eq!(
        world.get::<ActorAnimation>(robot).unwrap().playing(),
        "walk"
    );
}

#[cfg(feature = "render")]
#[test]
fn animated_moves_last_one_play_of_the_animation() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: format!("{}/assets", env!("CARGO_MANIFEST_DIR")),
            ..default()
        },
        ImagePlugin::default(),
        MeshPlugin,
        #[cfg(feature = "gizmos")]
        bevy::gizmos::GizmoPlugin,
        BonesCubedPlugin,
    ));
    #[cfg(feature = "gizmos")]
    app.init_asset::<bevy::gizmos::GizmoAsset>();
    app.init_asset::<StandardMaterial>()
        .init_asset::<bevy::shader::Shader>()
        .init_asset_loader::<bevy::shader::ShaderLoader>()
        .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
        .init_resource::<RayMap>()
        .add_message::<PointerHits>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            250,
        )));
    let proto = app
        .world()
        .resource::<AssetServer>()
        .load("placement/actors/proto.actor");
    let actor = app
        .world_mut()
        .spawn((ActorInstance(proto), Transform::from_xyz(0.5, 0.0, 0.5)))
        .id();
    let start = Instant::now();
    while app.world().get::<ActorAnimation>(actor).unwrap().playing() != "idle" {
        app.update();
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "actor assets did not finish loading"
        );
        thread::sleep(Duration::from_millis(2));
    }

    // Proto's walk animation is one second long.
    app.world_mut().write_message(
        MoveActorTo::logical(actor, LogicalPos::new(4, 0, 0))
            .with_animation("walk")
            .then_animation("idle")
            .transition_time(Duration::from_millis(200)),
    );
    app.update();
    let world = app.world();
    assert_eq!(
        world.get::<ActorAnimation>(actor).unwrap().playing(),
        "walk"
    );
    assert_eq!(
        world.get::<LogicalPos>(actor),
        Some(&LogicalPos::new(4, 0, 0))
    );
    assert!(world.get::<ActorMovement>(actor).is_some());

    let mut frames = 0;
    while app.world().get::<ActorMovement>(actor).is_some() {
        app.update();
        frames += 1;
        assert!(frames <= 4, "the move outlasted the animation");
    }
    assert_eq!(frames, 4);
    let world = app.world();
    assert_eq!(
        world.get::<Transform>(actor).unwrap().translation,
        Vec3::new(4.5, 0.0, 0.5)
    );
    assert_eq!(
        world.get::<ActorAnimation>(actor).unwrap().playing(),
        "idle"
    );
    let arrived: Vec<_> = app
        .world_mut()
        .resource_mut::<Messages<ActorArrived>>()
        .drain()
        .map(|arrived| arrived.actor)
        .collect();
    assert_eq!(arrived, [actor]);

    // Without an arrival animation, the movement animation keeps playing.
    app.world_mut().write_message(
        MoveActorTo::logical(actor, LogicalPos::new(0, 0, 0)).with_animation("walk"),
    );
    for _ in 0 .. 6 {
        app.update();
    }
    let world = app.world();
    assert!(world.get::<ActorMovement>(actor).is_none());
    assert_eq!(
        world.get::<ActorAnimation>(actor).unwrap().playing(),
        "walk"
    );
}

#[cfg(feature = "render")]
fn render_root(world: &World, actor: Entity) -> Option<Entity> {
    let mut renderers = world
        .get::<Children>(actor)?
        .iter()
        .filter(|&child| world.get::<Mesh3d>(child).is_some());
    let root = renderers.next()?;
    assert!(
        renderers.next().is_none(),
        "actor has multiple render meshes"
    );
    Some(root)
}

#[cfg(feature = "render")]
fn named_joint(world: &World, root: Entity, name: &str) -> Entity {
    world
        .get::<SkinnedMesh>(root)
        .unwrap()
        .joints
        .iter()
        .copied()
        .find(|&entity| world.get::<Name>(entity).unwrap().as_str() == name)
        .unwrap()
}
