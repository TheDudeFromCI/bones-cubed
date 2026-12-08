//! Schematics: capturing world boxes, pasting with markers and fixed actors,
//! undo, content IDs, and loading `.b3schem` files.

use std::path::Path;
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
use bones_cubed::actor::asset::Actor;
use bones_cubed::block::asset::Block;
use bones_cubed::block::rotation::RotationAxis;
use bones_cubed::edit::edit::PlaceFixedActor;
use bones_cubed::edit::queue::{EditEvent, EditId, EditQueue, EditSummary};
use bones_cubed::edit::shape::BlockBox;
use bones_cubed::schematic::capture::SchematicCapture;
use bones_cubed::schematic::format::{
    ActorConstructorData,
    SchematicError,
    SchematicFile,
    Version,
};
use bones_cubed::schematic::marker::SchematicMarker;
use bones_cubed::schematic::paste::PasteSchematic;
use bones_cubed::schematic::schematic::Schematic;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::fixed_actor::{FixedActor, FixedActorRotation, FixedActorTypes};
use bones_cubed::world::pack::{ContentRegistry, Pack};
use bones_cubed::world::pos::{BlockPos, ChunkPos, LocalPos};
use bones_cubed::world::world::BWorld;

#[derive(Resource)]
struct Packs(#[allow(dead_code)] Vec<Handle<Pack>>);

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

fn wait(app: &mut App, what: &str, mut done: impl FnMut(&mut App) -> bool) {
    let start = Instant::now();
    while !done(app) {
        app.update();
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{what} timed out"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

/// A headless app with the terrain and placement packs loaded, and extra
/// files in the default asset source.
fn application(files: &[(&str, Vec<u8>)]) -> App {
    let root = Dir::default();
    insert_asset_directory(&root, Path::new("assets/terrain"));
    insert_asset_directory(&root, Path::new("assets/placement"));
    for (path, bytes) in files {
        root.insert_asset(Path::new(path), bytes.clone());
    }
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
        #[cfg(feature = "gizmos")]
        bevy::gizmos::GizmoPlugin,
        BonesCubedPlugin,
    ));
    #[cfg(feature = "render")]
    app.init_asset::<StandardMaterial>()
        .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
        .init_resource::<RayMap>()
        .add_message::<PointerHits>();
    let server = app.world().resource::<AssetServer>().clone();
    let packs: Vec<Handle<Pack>> = ["terrain/terrain.pack", "placement/placement.pack"]
        .into_iter()
        .map(|path| server.load(path))
        .collect();
    app.insert_resource(Packs(packs.clone()));
    wait(&mut app, "packs", |app| {
        let registry = app.world().resource::<ContentRegistry>();
        packs
            .iter()
            .all(|pack| server.is_loaded_with_dependencies(pack.id()))
            && registry.contains_pack("terrain")
            && registry.contains_pack("placement")
    });
    app
}

fn block(app: &App, name: &str) -> Handle<Block> {
    app.world()
        .resource::<AssetServer>()
        .load(format!("terrain/blocks/{name}.block"))
}

fn air(app: &App) -> Handle<Block> {
    app.world()
        .resource::<bones_cubed::world::builtin::BuiltinContent>()
        .air()
        .clone()
}

/// A world with an edit queue and one air chunk at the origin.
fn world(app: &mut App) -> Entity {
    let air = air(app);
    let world = app
        .world_mut()
        .spawn((BWorld::default(), EditQueue::default()))
        .id();
    app.world_mut()
        .spawn((ChildOf(world), BChunk::new(ChunkPos::new(0, 0, 0), air)));
    world
}

fn queue(app: &mut App, world: Entity) -> Mut<'_, EditQueue> {
    app.world_mut().get_mut::<EditQueue>(world).unwrap()
}

fn event(app: &mut App, world: Entity) -> EditEvent {
    let start = Instant::now();
    loop {
        app.update();
        if let Some(event) = queue(app, world).poll() {
            // Let fixed actors spawn and sync.
            app.update();
            return event;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no edit event");
        thread::sleep(Duration::from_millis(1));
    }
}

fn applied(app: &mut App, world: Entity, id: EditId) -> EditSummary {
    match event(app, world) {
        EditEvent::Applied(done, summary) if done == id => summary,
        other => panic!("expected {id:?} to apply, got {other:?}"),
    }
}

fn chunk(app: &App, world: Entity) -> &BChunk {
    let chunk = app
        .world()
        .get::<BWorld>(world)
        .unwrap()
        .get_chunk(ChunkPos::new(0, 0, 0))
        .unwrap();
    app.world().get::<BChunk>(chunk).unwrap()
}

fn get(app: &App, world: Entity, pos: [i32; 3]) -> Handle<Block> {
    let pos = BlockPos::new(pos[0], pos[1], pos[2]);
    chunk(app, world).get_block(pos.local_pos()).clone()
}

fn actor_at(app: &App, world: Entity, pos: [i32; 3]) -> Option<Entity> {
    let pos = BlockPos::new(pos[0], pos[1], pos[2]);
    chunk(app, world).get_fixed_actor(pos.local_pos())
}

fn set(app: &mut App, world: Entity, pos: [i32; 3], block: &Handle<Block>) {
    let id = queue(app, world).push(bones_cubed::edit::edit::RegionModify::single(
        BlockPos::new(pos[0], pos[1], pos[2]),
        block.clone(),
    ));
    applied(app, world, id);
}

/// A door registered without a definition, two cells tall.
fn test_door(app: &mut App) -> Handle<Block> {
    app.world_mut()
        .resource_scope(|world, mut types: Mut<FixedActorTypes>| {
            let mut blocks = world.resource_mut::<Assets<Block>>();
            types.register_sized(&mut blocks, Handle::default(), "Door", UVec3::new(1, 2, 1))
        })
}

fn place_door(app: &mut App, world: Entity, door: &Handle<Block>, anchor: [i32; 3]) {
    let id = queue(app, world).push(PlaceFixedActor {
        anchor: BlockPos::new(anchor[0], anchor[1], anchor[2]),
        block: door.clone(),
    });
    applied(app, world, id);
}

fn capture(app: &mut App, world: Entity, min: [i32; 3], max: [i32; 3]) -> Schematic {
    let bounds = BlockBox::from_corners(
        BlockPos::new(min[0], min[1], min[2]),
        BlockPos::new(max[0], max[1], max[2]),
    );
    app.world_mut()
        .run_system_cached_with(
            |In((world, bounds)): In<(Entity, BlockBox)>, capture: SchematicCapture| {
                capture.capture(world, bounds)
            },
            (world, bounds),
        )
        .unwrap()
        .expect("the world exists")
}

fn paste(app: &mut App, world: Entity, schematic: &Schematic, origin: [i32; 3]) -> EditSummary {
    let id = queue(app, world).push(PasteSchematic {
        schematic: Arc::new(schematic.clone()),
        origin: BlockPos::new(origin[0], origin[1], origin[2]),
    });
    applied(app, world, id)
}

#[test]
fn captured_boxes_paste_elsewhere_with_their_fixed_actors() {
    let mut app = application(&[]);
    let world = world(&mut app);
    let (dirt, grass, air) = (block(&app, "dirt"), block(&app, "grass"), air(&app));
    let door = test_door(&mut app);
    set(&mut app, world, [1, 1, 1], &dirt);
    set(&mut app, world, [2, 1, 1], &grass);
    place_door(&mut app, world, &door, [3, 1, 1]);

    let schematic = capture(&mut app, world, [0, 0, 0], [3, 2, 1]);
    assert_eq!(schematic.size(), UVec3::new(4, 3, 2));
    assert_eq!(schematic.block(UVec3::new(1, 1, 1)), Some(&dirt));
    assert_eq!(schematic.block(UVec3::new(2, 1, 1)), Some(&grass));
    // The door's cells are air; the door becomes a constructor.
    assert_eq!(schematic.block(UVec3::new(3, 1, 1)), Some(&air));
    assert_eq!(schematic.block(UVec3::new(3, 2, 1)), Some(&air));
    assert_eq!(schematic.actors().len(), 1);
    assert_eq!(schematic.actors()[0].anchor, UVec3::new(3, 1, 1));
    assert_eq!(schematic.actors()[0].size, UVec3::new(1, 2, 1));
    assert!(schematic.cells().all(|(_, _, marker)| marker.is_none()));

    // A box that cuts the door leaves it out.
    let cut = capture(&mut app, world, [0, 0, 0], [3, 1, 1]);
    assert!(cut.actors().is_empty());
    assert_eq!(cut.block(UVec3::new(3, 1, 1)), Some(&air));

    // Cells outside loaded chunks are kept when pasting.
    let edge = capture(&mut app, world, [-1, 0, 0], [0, 0, 0]);
    assert_eq!(edge.marker(UVec3::ZERO), Some(SchematicMarker::Any));
    assert_eq!(edge.marker(UVec3::X), None);

    let summary = paste(&mut app, world, &schematic, [8, 0, 8]);
    assert_eq!(summary.changed, 3, "dirt, grass and the door");
    assert_eq!(get(&app, world, [9, 1, 9]), dirt);
    assert_eq!(get(&app, world, [10, 1, 9]), grass);
    let pasted = actor_at(&app, world, [11, 1, 9]).expect("the door is pasted");
    assert_eq!(actor_at(&app, world, [11, 2, 9]), Some(pasted));
    assert_eq!(
        app.world().get::<FixedActor>(pasted).unwrap().size(),
        UVec3::new(1, 2, 1)
    );

    // The paste is one undo entry.
    queue(&mut app, world).undo();
    assert!(matches!(
        event(&mut app, world),
        EditEvent::Undone(_, EditSummary { changed: 3, .. })
    ));
    assert_eq!(get(&app, world, [9, 1, 9]), air);
    assert_eq!(actor_at(&app, world, [11, 1, 9]), None);
    queue(&mut app, world).redo();
    event(&mut app, world);
    assert_eq!(get(&app, world, [10, 1, 9]), grass);
    assert!(actor_at(&app, world, [11, 2, 9]).is_some());

    // Pasting over the original replaces its door with a new one.
    let mut moved = schematic.clone();
    moved.set_block(UVec3::new(1, 1, 1), &grass);
    paste(&mut app, world, &moved, [0, 0, 0]);
    assert_eq!(get(&app, world, [1, 1, 1]), grass);
    assert!(actor_at(&app, world, [3, 1, 1]).is_some());
}

#[test]
fn markers_decide_which_world_cells_stay() {
    let mut app = application(&[]);
    let world = world(&mut app);
    let (dirt, grass, air) = (block(&app, "dirt"), block(&app, "grass"), air(&app));
    // Not solid, and not the world's air block.
    let plant = block(&app, "air");
    let door = test_door(&mut app);
    // A row of: air, dirt, a non-solid block and a door.
    set(&mut app, world, [1, 0, 0], &dirt);
    set(&mut app, world, [2, 0, 0], &plant);
    place_door(&mut app, world, &door, [3, 0, 0]);
    let before: Vec<_> = (0 .. 4).map(|x| get(&app, world, [x, 0, 0])).collect();

    let mut schematic = Schematic::new(UVec3::new(4, 1, 1), grass.clone());
    let cases = [
        (None, [false, false, false, false]),
        (Some(SchematicMarker::Any), [true, true, true, true]),
        (Some(SchematicMarker::AnySolid), [false, true, false, false]),
        (
            Some(SchematicMarker::AnyNonSolid),
            [true, false, true, true],
        ),
        (Some(SchematicMarker::AnyNonAir), [false, true, true, true]),
    ];
    for (marker, kept) in cases {
        for x in 0 .. 4 {
            schematic.set_marker(UVec3::new(x, 0, 0), marker);
        }
        let summary = paste(&mut app, world, &schematic, [0, 0, 0]);
        let replaced = kept.iter().filter(|kept| !**kept).count();
        // Replacing the door also removes it: one more change.
        let door_removed = !kept[3];
        assert_eq!(
            summary.changed,
            replaced + usize::from(door_removed),
            "{marker:?}"
        );
        for x in 0 .. 4 {
            let pos = [x as i32, 0, 0];
            if kept[x] {
                assert_eq!(get(&app, world, pos), before[x], "{marker:?} keeps {x}");
            } else {
                assert_eq!(get(&app, world, pos), grass, "{marker:?} replaces {x}");
            }
        }
        assert_eq!(actor_at(&app, world, [3, 1, 0]).is_some(), kept[3]);
        if door_removed {
            assert_eq!(
                get(&app, world, [3, 1, 0]),
                air,
                "the door's top is cleared"
            );
        }

        // A paste that changes nothing adds no undo entry.
        if summary.changed > 0 {
            queue(&mut app, world).undo();
            event(&mut app, world);
        }
        let after: Vec<_> = (0 .. 4).map(|x| get(&app, world, [x, 0, 0])).collect();
        assert_eq!(after, before, "{marker:?} undo");
        assert!(
            actor_at(&app, world, [3, 1, 0]).is_some(),
            "{marker:?} undo"
        );
    }
}

#[test]
fn schematics_convert_to_content_ids_and_back() {
    let mut app = application(&[]);
    let (dirt, grass, air) = (block(&app, "dirt"), block(&app, "grass"), air(&app));
    let mut schematic = Schematic::new(UVec3::new(2, 2, 2), air.clone());
    schematic.set_block(UVec3::ZERO, &dirt);
    schematic.set_block(UVec3::ONE, &grass);
    // An entry no cell uses any more is left out of the file.
    schematic.set_block(UVec3::X, &dirt);
    schematic.set_block(UVec3::X, &air);
    schematic.set_marker(UVec3::Y, Some(SchematicMarker::AnySolid));

    let registry = app.world().resource::<ContentRegistry>();
    let file = schematic.to_file(registry).unwrap();
    let ids: Vec<_> = file.palette.iter().map(ToString::to_string).collect();
    assert_eq!(
        ids,
        [
            "<block:terrain:dirt>",
            "<block:bones3:air>",
            "<block:terrain:grass>"
        ]
    );
    assert_eq!(file.packs["terrain"], Version::new(1, 0, 0));
    assert!(file.packs.contains_key("bones3"));

    let decoded = SchematicFile::decode(&file.encode().unwrap()).unwrap();
    let back = Schematic::from_file(&decoded, registry).unwrap();
    let cells = |schematic: &Schematic| {
        schematic
            .cells()
            .map(|(pos, block, marker)| (pos, block.clone(), marker))
            .collect::<Vec<_>>()
    };
    assert_eq!(cells(&back), cells(&schematic));

    let mut newer = decoded.clone();
    newer
        .packs
        .insert("terrain".to_owned(), Version::new(2, 0, 0));
    assert!(matches!(
        Schematic::from_file(&newer, registry),
        Err(SchematicError::IncompatiblePack { pack, .. }) if pack == "terrain"
    ));
    let mut missing = decoded.clone();
    missing.palette[0] = "<block:elsewhere:rock>".parse().unwrap();
    missing
        .packs
        .insert("elsewhere".to_owned(), Version::new(1, 0, 0));
    assert!(matches!(
        Schematic::from_file(&missing, registry),
        Err(SchematicError::MissingPack(pack)) if pack == "elsewhere"
    ));
    let mut unknown = decoded;
    unknown.palette[0] = "<block:terrain:rock>".parse().unwrap();
    assert!(matches!(
        Schematic::from_file(&unknown, registry),
        Err(SchematicError::MissingContent(_))
    ));

    // A block without a content ID cannot be saved.
    let door = test_door(&mut app);
    let registry = app.world().resource::<ContentRegistry>();
    schematic.set_block(UVec3::ZERO, &door);
    assert!(matches!(
        schematic.to_file(registry),
        Err(SchematicError::Unregistered)
    ));
}

#[test]
fn b3schem_files_load_and_paste_their_fixed_actors() {
    let mut file = SchematicFile {
        size: UVec3::new(2, 2, 1),
        packs: [
            ("bones3".to_owned(), Version::new(0, 1, 0)),
            ("terrain".to_owned(), Version::new(1, 0, 0)),
            ("placement".to_owned(), Version::new(1, 0, 0)),
        ]
        .into(),
        palette: vec![
            "<block:bones3:air>".parse().unwrap(),
            "<block:terrain:dirt>".parse().unwrap(),
        ],
        states: vec![0, 2],
        cells: vec![1, 0, 1, 0],
        markers: vec![None; 4],
        actors: vec![ActorConstructorData {
            anchor: UVec3::new(1, 0, 0),
            size: UVec3::new(1, 2, 1),
            actor: "<actor:placement:door>".parse().unwrap(),
            rotation: FixedActorRotation::Right,
        }],
        compositions: Vec::new(),
    };
    file.markers[2] = Some(SchematicMarker::AnyNonAir);
    let bytes = file.encode().unwrap();
    let mut app = application(&[("structures/gate.b3schem", bytes)]);
    let handle: Handle<Schematic> = app
        .world()
        .resource::<AssetServer>()
        .load("structures/gate.b3schem");
    let server = app.world().resource::<AssetServer>().clone();
    wait(&mut app, "schematic", |_| {
        server.is_loaded_with_dependencies(handle.id())
    });
    let schematic = app
        .world()
        .resource::<Assets<Schematic>>()
        .get(&handle)
        .unwrap()
        .clone();
    let (dirt, air) = (block(&app, "dirt"), air(&app));
    assert_eq!(schematic.block_with_state(UVec3::ZERO), Some((&dirt, 2)));
    assert_eq!(schematic.block(UVec3::X), Some(&air));
    assert_eq!(schematic.marker(UVec3::Y), Some(SchematicMarker::AnyNonAir));
    let door: Handle<Actor> = server.load("placement/actors/door.actor");
    assert_eq!(schematic.actors()[0].actor, door);

    // The pack registered the door already; registering again is harmless.
    let ready = app
        .world_mut()
        .resource_scope(|world, mut types: Mut<FixedActorTypes>| {
            world.resource_scope(|world, mut blocks: Mut<Assets<Block>>| {
                schematic.register_fixed_actors(
                    world.resource::<Assets<Actor>>(),
                    &mut blocks,
                    &mut types,
                )
            })
        });
    assert!(ready);

    let world = world(&mut app);
    let summary = paste(&mut app, world, &schematic, [4, 4, 4]);
    assert_eq!(summary.changed, 3, "two dirt blocks and the door");
    assert_eq!(get(&app, world, [4, 4, 4]), dirt);
    assert_eq!(
        chunk(&app, world).get_block_with_state(LocalPos::new(4, 4, 4)),
        (&dirt, 2)
    );
    assert_eq!(get(&app, world, [4, 5, 4]), dirt);
    let actor = actor_at(&app, world, [5, 4, 4]).expect("the door is placed");
    assert_eq!(actor_at(&app, world, [5, 5, 4]), Some(actor));
    assert_eq!(
        app.world().get::<FixedActor>(actor).unwrap().rotation(),
        FixedActorRotation::Right,
    );

    let mut copy = capture(&mut app, world, [4, 4, 4], [4, 4, 4]);
    assert_eq!(copy.block_with_state(UVec3::ZERO), Some((&dirt, 2)));
    copy.set_block_with_state(UVec3::ZERO, &dirt, 1);
    assert_eq!(paste(&mut app, world, &copy, [4, 4, 4]).changed, 1);
    queue(&mut app, world).undo();
    assert!(matches!(event(&mut app, world), EditEvent::Undone(..)));
    let local = LocalPos::new(4, 4, 4);
    assert_eq!(chunk(&app, world).get_block_with_state(local), (&dirt, 2));
    queue(&mut app, world).redo();
    assert!(matches!(event(&mut app, world), EditEvent::Redone(..)));
    assert_eq!(chunk(&app, world).get_block_with_state(local), (&dirt, 1));
}

#[test]
fn rotated_and_mirrored_schematics_paste_turned() {
    let mut app = application(&[]);
    let world = world(&mut app);
    let (dirt, air) = (block(&app, "dirt"), air(&app));
    let debug: Handle<Block> = app
        .world()
        .resource::<AssetServer>()
        .load("placement/blocks/debug.block");
    let blocks = app.world().resource::<Assets<Block>>();
    let model = blocks.get(&debug).unwrap();
    // Start with a tilted block so the schematic must turn about world Y.
    let tilted = model.rotate_around(0, RotationAxis::X);
    let turned = (0 .. 3).fold(tilted, |state, _| {
        model.rotate_around(state, RotationAxis::Y)
    });
    assert_ne!(turned, tilted);
    let mut schematic = Schematic::new(UVec3::new(3, 1, 1), dirt.clone());
    schematic.set_block_with_state(UVec3::new(2, 0, 0), &debug, tilted);
    let rotated = schematic.rotated(1, blocks);
    let mirrored_y = schematic.mirrored(Default::default(), blocks);
    let mirrored_x = schematic.mirrored(bones_cubed::edit::shape::Axis::X, blocks);
    let reflected = model.mirror(tilted, RotationAxis::X);
    assert!(bones_cubed::block::rotation::is_mirrored(reflected));
    assert_eq!(
        rotated
            .rotated(-1, blocks)
            .block_with_state(UVec3::new(2, 0, 0)),
        Some((&debug, tilted)),
    );

    paste(&mut app, world, &rotated, [4, 0, 4]);
    assert_eq!(get(&app, world, [4, 0, 4]), dirt);
    assert_eq!(
        chunk(&app, world).get_block_with_state(LocalPos::new(4, 0, 6)),
        (&debug, turned),
    );
    assert_eq!(get(&app, world, [5, 0, 4]), air);

    paste(&mut app, world, &mirrored_y, [8, 0, 8]);
    assert_eq!(get(&app, world, [8, 0, 8]), dirt, "mirroring along Y");
    paste(&mut app, world, &mirrored_x, [8, 1, 8]);
    assert_eq!(
        chunk(&app, world).get_block_with_state(LocalPos::new(8, 1, 8)),
        (&debug, reflected),
    );
    assert_eq!(get(&app, world, [10, 1, 8]), dirt);
}

#[test]
fn composite_blocks_combine_turn_undo_and_copy_between_worlds() {
    use bones_cubed::block::rotation::RotationAxis;
    use bones_cubed::block::shape::{ShapeProperties, Slab};
    use bones_cubed::edit::edit::{AddToComposite, RotateBlock};
    use bones_cubed::world::builtin::BuiltinContent;

    let mut app = application(&[]);
    let source = world(&mut app);
    let (slab, dirt) = (block(&app, "dirt_slab"), block(&app, "dirt"));
    let composite = app.world().resource::<BuiltinContent>().composite().clone();
    wait(&mut app, "slab", |app| {
        app.world().resource::<Assets<Block>>().contains(&slab)
    });
    let half = ShapeProperties::Slab(Slab {
        height: 3,
        centered: false,
    })
    .apply(0);
    let pos = BlockPos::new(2, 3, 4);
    let state_at = |app: &App, world| {
        let chunk = chunk(app, world);
        let (block, state) = chunk.get_block_with_state(pos.local_pos());
        (block.clone(), state)
    };
    let parts_at = |app: &App, world| {
        let chunk = chunk(app, world);
        let (_, state) = chunk.get_block_with_state(pos.local_pos());
        chunk.composition(state).unwrap().to_vec()
    };

    // Adding to air places the block itself.
    let add = |block: &Handle<Block>, state| AddToComposite {
        pos,
        block: block.clone(),
        state,
    };
    let id = queue(&mut app, source).push(add(&slab, half));
    applied(&mut app, source, id);
    assert_eq!(state_at(&app, source), (slab.clone(), half));

    // A second block makes the cell composite.
    let upside_down = app
        .world()
        .resource::<Assets<Block>>()
        .get(&slab)
        .unwrap()
        .facing(half, IVec3::NEG_Y);
    let id = queue(&mut app, source).push(add(&slab, upside_down));
    applied(&mut app, source, id);
    assert_eq!(state_at(&app, source).0, composite);
    assert_eq!(
        parts_at(&app, source),
        [(slab.clone(), half), (slab.clone(), upside_down)]
    );

    // Turning a composite block turns every part.
    let id = queue(&mut app, source).push(RotateBlock {
        pos,
        axis: RotationAxis::X,
    });
    applied(&mut app, source, id);
    let blocks = app.world().resource::<Assets<Block>>();
    let asset = blocks.get(&slab).unwrap();
    let turned = [half, upside_down].map(|state| asset.rotate_around(state, RotationAxis::X));
    assert_eq!(
        parts_at(&app, source),
        [(slab.clone(), turned[0]), (slab.clone(), turned[1])]
    );
    assert_eq!(asset.basis(turned[0])[1], IVec3::Z);

    // Undo returns to the composition before the turn.
    let id = queue(&mut app, source).undo();
    assert!(matches!(event(&mut app, source), EditEvent::Undone(undone, _) if undone == id));
    assert_eq!(
        parts_at(&app, source),
        [(slab.clone(), half), (slab.clone(), upside_down)]
    );

    // Another world has its own composition list, so a copy brings the parts.
    let target = world(&mut app);
    set(&mut app, target, [0, 0, 0], &dirt);
    let id = queue(&mut app, target).push(AddToComposite {
        pos: BlockPos::new(0, 0, 0),
        block: slab.clone(),
        state: 0,
    });
    applied(&mut app, target, id);
    let schematic = capture(&mut app, source, [2, 3, 4], [2, 3, 4]);
    assert_eq!(schematic.compositions().len(), 1);
    paste(&mut app, target, &schematic, [2, 3, 4]);
    assert_eq!(state_at(&app, target).0, composite);
    assert_eq!(
        parts_at(&app, target),
        [(slab.clone(), half), (slab.clone(), upside_down)]
    );
    assert_eq!(chunk(&app, target).compositions().len(), 2);

    // Compositions survive the schematic file format.
    let registry = app.world().resource::<ContentRegistry>();
    let file = schematic.to_file(registry).unwrap();
    let decoded = SchematicFile::decode(&file.encode().unwrap()).unwrap();
    let back = Schematic::from_file(&decoded, registry).unwrap();
    assert_eq!(back.compositions(), schematic.compositions());
    assert_eq!(
        back.block_with_state(UVec3::ZERO),
        schematic.block_with_state(UVec3::ZERO)
    );
}

#[test]
fn rotated_schematic_pastes_a_rotated_actor_and_its_footprint() {
    let mut app = application(&[]);
    let world = world(&mut app);
    let marker = app
        .world_mut()
        .resource_scope(|world, mut types: Mut<FixedActorTypes>| {
            types.register_sized(
                &mut world.resource_mut::<Assets<Block>>(),
                Handle::default(),
                "Wide actor",
                UVec3::new(1, 1, 2),
            )
        });
    let id = queue(&mut app, world).push(
        PlaceFixedActor {
            anchor: BlockPos::new(1, 0, 1),
            block: marker,
        }
        .with_rotation(FixedActorRotation::Left),
    );
    assert_eq!(applied(&mut app, world, id).changed, 1);

    let schematic = capture(&mut app, world, [1, 0, 1], [2, 0, 1]);
    assert_eq!(schematic.actors()[0].rotation, FixedActorRotation::Left);
    assert_eq!(schematic.actors()[0].size, UVec3::new(2, 1, 1));
    let rotated = schematic.rotated(1, app.world().resource::<Assets<Block>>());
    assert_eq!(paste(&mut app, world, &rotated, [4, 0, 4]).changed, 1);
    let actor = actor_at(&app, world, [4, 0, 4]).unwrap();
    assert_eq!(actor_at(&app, world, [4, 0, 5]), Some(actor));
    assert_eq!(actor_at(&app, world, [5, 0, 4]), None);
    let fixed = app.world().get::<FixedActor>(actor).unwrap();
    assert_eq!(fixed.rotation(), FixedActorRotation::Half);
    assert_eq!(fixed.size(), UVec3::new(1, 1, 2));
    let transform = app.world().get::<Transform>(actor).unwrap();
    assert!(
        transform
            .translation
            .abs_diff_eq(Vec3::new(4.5, 0.0, 5.0), 0.0001)
    );
    assert!((transform.rotation * Vec3::X).abs_diff_eq(Vec3::NEG_X, 0.0001));
}
