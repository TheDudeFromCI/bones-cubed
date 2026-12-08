//! The edit queue: shapes and filters in worlds, clipping, undo and redo,
//! fixed actors, and chunks loaded or created through world files.

use std::path::Path;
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
use bones_cubed::actor::ActorUuid;
use bones_cubed::block::asset::Block;
use bones_cubed::edit::edit::{Edit, EditContext, PlaceFixedActor, RegionModify, RemoveFixedActor};
use bones_cubed::edit::filter::{Replace, SingleBlock, WeightedMix};
use bones_cubed::edit::queue::{EditEvent, EditId, EditQueue, EditSummary, HistoryState};
use bones_cubed::edit::shape::{BlockBox, Cuboid, Sphere};
use bones_cubed::edit::writer::EditWriter;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::fixed_actor::{FixedActor, FixedActorRotation, FixedActorTypes};
use bones_cubed::world::pack::Pack;
use bones_cubed::world::pos::{BlockPos, ChunkPos};
use bones_cubed::world::world::BWorld;

#[derive(Resource)]
struct TerrainPack(#[allow(dead_code)] Handle<Pack>);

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

/// A headless app with the terrain pack loaded.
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
    let pack: Handle<Pack> = app
        .world()
        .resource::<AssetServer>()
        .load("terrain/terrain.pack");
    app.insert_resource(TerrainPack(pack.clone()));
    let start = Instant::now();
    while !app
        .world()
        .resource::<AssetServer>()
        .is_loaded_with_dependencies(pack.id())
    {
        app.update();
        assert!(start.elapsed() < Duration::from_secs(10), "pack timed out");
        thread::sleep(Duration::from_millis(2));
    }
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

/// A world with an edit queue and air chunks at these positions.
fn world_with_chunks(app: &mut App, chunks: &[ChunkPos]) -> Entity {
    let air = air(app);
    let world = app
        .world_mut()
        .spawn((BWorld::default(), EditQueue::default()))
        .id();
    for &pos in chunks {
        app.world_mut()
            .spawn((ChildOf(world), BChunk::new(pos, air.clone())));
    }
    world
}

fn queue(app: &mut App, world: Entity) -> Mut<'_, EditQueue> {
    app.world_mut().get_mut::<EditQueue>(world).unwrap()
}

/// Runs frames until the queue reports an event.
fn event(app: &mut App, world: Entity) -> EditEvent {
    let start = Instant::now();
    loop {
        app.update();
        if let Some(event) = queue(app, world).poll() {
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

fn get(app: &App, world: Entity, pos: BlockPos) -> Option<Handle<Block>> {
    let chunk = app
        .world()
        .get::<BWorld>(world)
        .unwrap()
        .get_chunk(pos.chunk_pos())?;
    Some(
        app.world()
            .get::<BChunk>(chunk)
            .unwrap()
            .get_block(pos.local_pos())
            .clone(),
    )
}

fn count(app: &App, world: Entity, bounds: BlockBox, block: &Handle<Block>) -> usize {
    bounds
        .blocks()
        .filter(|pos| get(app, world, *pos).as_ref() == Some(block))
        .count()
}

fn corners(a: [i32; 3], b: [i32; 3]) -> BlockBox {
    BlockBox::from_corners(
        BlockPos::new(a[0], a[1], a[2]),
        BlockPos::new(b[0], b[1], b[2]),
    )
}

#[test]
fn region_modify_fills_across_chunks_and_undo_redo_restore_it() {
    let mut app = application();
    let world = world_with_chunks(&mut app, &[ChunkPos::new(0, 0, 0), ChunkPos::new(1, 0, 0)]);
    let (dirt, air) = (block(&app, "dirt"), air(&app));
    let bounds = corners([10, 2, 3], [20, 4, 5]);
    let id =
        queue(&mut app, world).push(RegionModify::new(Cuboid(bounds), SingleBlock(dirt.clone())));
    assert_eq!(
        applied(&mut app, world, id),
        EditSummary {
            changed: 11 * 3 * 3,
            clipped: 0
        }
    );
    assert_eq!(count(&app, world, bounds, &dirt), 99);
    assert_eq!(get(&app, world, BlockPos::new(9, 2, 3)), Some(air.clone()));
    assert_eq!(queue(&mut app, world).undo_len(), 1);

    let id = queue(&mut app, world).undo();
    assert_eq!(
        event(&mut app, world),
        EditEvent::Undone(
            id,
            EditSummary {
                changed: 99,
                clipped: 0
            }
        )
    );
    assert_eq!(count(&app, world, bounds, &air), 99);
    let id = queue(&mut app, world).redo();
    assert_eq!(
        event(&mut app, world),
        EditEvent::Redone(
            id,
            EditSummary {
                changed: 99,
                clipped: 0
            }
        )
    );
    assert_eq!(count(&app, world, bounds, &dirt), 99);

    let mut edits = queue(&mut app, world);
    let (first, second, third) = (edits.undo(), edits.undo(), edits.redo());
    assert_eq!(
        event(&mut app, world),
        EditEvent::Undone(
            first,
            EditSummary {
                changed: 99,
                clipped: 0
            }
        )
    );
    assert_eq!(event(&mut app, world), EditEvent::NothingToUndo(second));
    assert!(matches!(event(&mut app, world), EditEvent::Redone(id, _) if id == third));
    assert_eq!(count(&app, world, bounds, &dirt), 99);
}

#[test]
fn edits_run_in_order_and_new_edits_clear_redo() {
    let mut app = application();
    let world = world_with_chunks(&mut app, &[ChunkPos::new(0, 0, 0)]);
    let (dirt, grass, air) = (block(&app, "dirt"), block(&app, "grass"), air(&app));
    let bounds = corners([0, 0, 0], [7, 0, 7]);
    let half = corners([0, 0, 0], [3, 0, 7]);
    let mut edits = queue(&mut app, world);
    let fill = edits.push(RegionModify::new(Cuboid(bounds), SingleBlock(dirt.clone())));
    // Queued at once, the replacement only sees dirt once the fill ran.
    let replace = edits.push(RegionModify::new(
        Cuboid(half),
        Replace {
            from: dirt.clone(),
            to: grass.clone(),
        },
    ));
    assert_eq!(applied(&mut app, world, fill).changed, 64);
    assert_eq!(applied(&mut app, world, replace).changed, 32);
    assert_eq!(count(&app, world, bounds, &grass), 32);
    assert_eq!(count(&app, world, bounds, &dirt), 32);

    let undo = queue(&mut app, world).undo();
    assert!(matches!(event(&mut app, world), EditEvent::Undone(id, _) if id == undo));
    assert_eq!(queue(&mut app, world).redo_len(), 1);
    let id =
        queue(&mut app, world).push(RegionModify::single(BlockPos::new(15, 0, 15), dirt.clone()));
    applied(&mut app, world, id);
    assert_eq!(queue(&mut app, world).redo_len(), 0);
    let redo = queue(&mut app, world).redo();
    assert_eq!(event(&mut app, world), EditEvent::NothingToRedo(redo));

    // An edit that changes nothing is not an undo entry.
    let before = queue(&mut app, world).undo_len();
    let id = queue(&mut app, world).push(RegionModify::new(
        Cuboid(bounds),
        Replace {
            from: grass.clone(),
            to: grass.clone(),
        },
    ));
    assert_eq!(applied(&mut app, world, id).changed, 0);
    assert_eq!(queue(&mut app, world).undo_len(), before);
    assert_eq!(get(&app, world, BlockPos::new(0, 1, 0)), Some(air));
}

#[test]
fn history_keeps_the_newest_entries() {
    let mut app = application();
    let world = world_with_chunks(&mut app, &[ChunkPos::new(0, 0, 0)]);
    let dirt = block(&app, "dirt");
    assert_eq!(queue(&mut app, world).history_limit(), 256);
    queue(&mut app, world).set_history_limit(2);
    for x in 0 .. 3 {
        let id =
            queue(&mut app, world).push(RegionModify::single(BlockPos::new(x, 0, 0), dirt.clone()));
        applied(&mut app, world, id);
    }
    assert_eq!(queue(&mut app, world).undo_len(), 2);
    for _ in 0 .. 3 {
        queue(&mut app, world).undo();
    }
    assert!(matches!(event(&mut app, world), EditEvent::Undone(..)));
    assert!(matches!(event(&mut app, world), EditEvent::Undone(..)));
    assert!(matches!(
        event(&mut app, world),
        EditEvent::NothingToUndo(..)
    ));
    // The oldest edit fell out of the history and stays.
    assert_eq!(get(&app, world, BlockPos::new(0, 0, 0)), Some(dirt));
    assert_ne!(
        get(&app, world, BlockPos::new(1, 0, 0)),
        get(&app, world, BlockPos::new(0, 0, 0))
    );
}

#[test]
fn history_states_tell_whether_a_world_changed() {
    let mut app = application();
    let world = world_with_chunks(&mut app, &[ChunkPos::new(0, 0, 0)]);
    let dirt = block(&app, "dirt");
    let state = |app: &mut App| queue(app, world).history_state();
    let edit = |app: &mut App, x: i32| {
        let id = queue(app, world).push(RegionModify::single(BlockPos::new(x, 0, 0), dirt.clone()));
        applied(app, world, id);
    };
    let saved = state(&mut app);
    assert_eq!(saved, HistoryState::default());

    edit(&mut app, 0);
    let first = state(&mut app);
    assert_ne!(first, saved);
    // An edit that changes nothing keeps the state.
    edit(&mut app, 0);
    assert_eq!(state(&mut app), first);

    // Undoing goes back to the saved state; redoing comes forward again.
    queue(&mut app, world).undo();
    event(&mut app, world);
    assert_eq!(state(&mut app), saved);
    queue(&mut app, world).redo();
    event(&mut app, world);
    assert_eq!(state(&mut app), first);

    // Forgetting the history keeps the state, and undoing a later edit
    // comes back to it.
    queue(&mut app, world).clear_history();
    assert_eq!(state(&mut app), first);
    edit(&mut app, 1);
    assert_ne!(state(&mut app), first);
    queue(&mut app, world).undo();
    event(&mut app, world);
    assert_eq!(state(&mut app), first);

    // Edits that fall out of the history are never undone back to.
    queue(&mut app, world).set_history_limit(1);
    edit(&mut app, 2);
    edit(&mut app, 3);
    queue(&mut app, world).undo();
    event(&mut app, world);
    assert_ne!(state(&mut app), first);

    // Without history, every change is a new state.
    queue(&mut app, world).set_history_limit(0);
    let before = state(&mut app);
    edit(&mut app, 4);
    assert_ne!(state(&mut app), before);
}

#[test]
fn edits_without_a_chunk_source_clip_missing_chunks() {
    let mut app = application();
    let world = world_with_chunks(&mut app, &[ChunkPos::new(0, 0, 0)]);
    let (dirt, air) = (block(&app, "dirt"), air(&app));
    // Half the box is in a chunk that is not loaded.
    let bounds = corners([12, 0, 0], [19, 0, 0]);
    let id =
        queue(&mut app, world).push(RegionModify::new(Cuboid(bounds), SingleBlock(dirt.clone())));
    assert_eq!(
        applied(&mut app, world, id),
        EditSummary {
            changed: 4,
            clipped: 4
        }
    );
    assert_eq!(count(&app, world, bounds, &dirt), 4);
    let id = queue(&mut app, world).undo();
    assert_eq!(
        event(&mut app, world),
        EditEvent::Undone(
            id,
            EditSummary {
                changed: 4,
                clipped: 0
            }
        )
    );
    assert_eq!(count(&app, world, corners([12, 0, 0], [15, 0, 0]), &air), 4);
}

#[test]
fn shapes_and_seeded_mixes_redo_exactly() {
    let mut app = application();
    let world = world_with_chunks(&mut app, &[ChunkPos::new(0, 0, 0)]);
    let (dirt, grass) = (block(&app, "dirt"), block(&app, "grass"));
    let sphere = Sphere::around(BlockPos::new(8, 8, 8), 5);
    let bounds = bones_cubed::edit::shape::Shape::bounds(&sphere);
    let mix = WeightedMix::new(42, [(dirt.clone(), 1), (grass.clone(), 1)]);
    let id = queue(&mut app, world).push(RegionModify::new(sphere, mix));
    let changed = applied(&mut app, world, id).changed;
    let snapshot: Vec<_> = bounds.blocks().map(|pos| get(&app, world, pos)).collect();
    let (dirt_count, grass_count) = (
        count(&app, world, bounds, &dirt),
        count(&app, world, bounds, &grass),
    );
    assert_eq!(dirt_count + grass_count, changed);
    assert!(dirt_count > changed / 3 && grass_count > changed / 3);
    queue(&mut app, world).undo();
    event(&mut app, world);
    queue(&mut app, world).redo();
    event(&mut app, world);
    let again: Vec<_> = bounds.blocks().map(|pos| get(&app, world, pos)).collect();
    assert_eq!(snapshot, again);
}

fn door(app: &mut App) -> Handle<Block> {
    let world = app.world_mut();
    world.resource_scope(|world, mut types: Mut<FixedActorTypes>| {
        let mut blocks = world.resource_mut::<Assets<Block>>();
        types.register_sized(&mut blocks, Handle::default(), "Door", UVec3::new(1, 2, 1))
    })
}

fn actor_at(app: &App, world: Entity, pos: BlockPos) -> Option<Entity> {
    let chunk = app
        .world()
        .get::<BWorld>(world)
        .unwrap()
        .get_chunk(pos.chunk_pos())?;
    app.world()
        .get::<BChunk>(chunk)
        .unwrap()
        .get_fixed_actor(pos.local_pos())
}

#[test]
fn fixed_actors_are_placed_removed_and_restored_across_chunks() {
    let mut app = application();
    let world = world_with_chunks(&mut app, &[ChunkPos::new(0, 0, 0), ChunkPos::new(0, 1, 0)]);
    let (door, dirt, air) = (door(&mut app), block(&app, "dirt"), air(&app));
    // The door's top cell is in the chunk above.
    let (bottom, top) = (BlockPos::new(4, 15, 4), BlockPos::new(4, 16, 4));
    let id = queue(&mut app, world).push(
        PlaceFixedActor {
            anchor: bottom,
            block: door.clone(),
        }
        .with_rotation(FixedActorRotation::Left),
    );
    assert_eq!(applied(&mut app, world, id).changed, 1);
    app.update();
    let actor = actor_at(&app, world, top).expect("door occupies its top cell");
    assert_eq!(actor_at(&app, world, bottom), Some(actor));
    let uuid = *app.world().get::<ActorUuid>(actor).unwrap();
    assert_eq!(
        app.world().get::<FixedActor>(actor).unwrap().size(),
        UVec3::new(1, 2, 1)
    );

    // Region edits leave fixed actor cells alone.
    let id = queue(&mut app, world).push(RegionModify::new(
        Cuboid(corners([3, 14, 3], [5, 17, 5])),
        SingleBlock(dirt.clone()),
    ));
    assert_eq!(applied(&mut app, world, id).changed, 3 * 4 * 3 - 2);
    assert_eq!(get(&app, world, top), Some(door.clone()));
    queue(&mut app, world).undo();
    event(&mut app, world);

    // Removing it by its top cell clears both cells.
    let id = queue(&mut app, world).push(RemoveFixedActor(top));
    assert_eq!(applied(&mut app, world, id).changed, 1);
    app.update();
    assert!(app.world().get_entity(actor).is_err());
    for pos in [bottom, top] {
        assert_eq!(get(&app, world, pos), Some(air.clone()), "{pos:?}");
        assert_eq!(actor_at(&app, world, pos), None);
    }

    // Undoing the removal brings the same actor back.
    queue(&mut app, world).undo();
    assert!(matches!(
        event(&mut app, world),
        EditEvent::Undone(_, EditSummary { changed: 1, .. })
    ));
    app.update();
    let restored = actor_at(&app, world, bottom).unwrap();
    assert_eq!(actor_at(&app, world, top), Some(restored));
    assert_eq!(*app.world().get::<ActorUuid>(restored).unwrap(), uuid);
    assert_eq!(
        app.world().get::<FixedActor>(restored).unwrap().rotation(),
        FixedActorRotation::Left
    );
    let rotation = app.world().get::<Transform>(restored).unwrap().rotation;
    assert!((rotation * Vec3::X).abs_diff_eq(Vec3::Z, 0.0001));

    // Undoing the placement removes it again.
    queue(&mut app, world).undo();
    event(&mut app, world);
    app.update();
    assert_eq!(actor_at(&app, world, bottom), None);
    assert_eq!(get(&app, world, top), Some(air.clone()));

    // A door that does not fit is not placed.
    let id = queue(&mut app, world).push(RegionModify::single(top, dirt.clone()));
    applied(&mut app, world, id);
    let id = queue(&mut app, world).push(PlaceFixedActor {
        anchor: bottom,
        block: door.clone(),
    });
    assert_eq!(applied(&mut app, world, id).changed, 0);
    // Marker blocks are not written by region edits.
    let id = queue(&mut app, world).push(RegionModify::single(BlockPos::new(1, 1, 1), door));
    assert_eq!(applied(&mut app, world, id).changed, 0);
}

/// Removes the fixed actor at a cell, then writes a block where it stood.
struct ReplaceActor {
    pos: BlockPos,
    block: Handle<Block>,
}

impl Edit for ReplaceActor {
    fn chunks(&self, _: &EditContext) -> Vec<ChunkPos> {
        vec![self.pos.chunk_pos()]
    }

    fn apply(&self, writer: &mut EditWriter) {
        writer.remove_fixed_actor(self.pos);
        writer.set_block(self.pos, &self.block);
    }
}

#[test]
fn undo_restores_an_actor_whose_cells_the_edit_wrote() {
    let mut app = application();
    let world = world_with_chunks(&mut app, &[ChunkPos::new(0, 0, 0)]);
    let (door, dirt, air) = (door(&mut app), block(&app, "dirt"), air(&app));
    let (bottom, top) = (BlockPos::new(2, 2, 2), BlockPos::new(2, 3, 2));
    let id = queue(&mut app, world).push(PlaceFixedActor {
        anchor: bottom,
        block: door.clone(),
    });
    applied(&mut app, world, id);
    app.update();

    let id = queue(&mut app, world).push(ReplaceActor {
        pos: bottom,
        block: dirt.clone(),
    });
    assert_eq!(applied(&mut app, world, id).changed, 2);
    app.update();
    assert_eq!(get(&app, world, bottom), Some(dirt.clone()));
    assert_eq!(get(&app, world, top), Some(air.clone()));
    assert_eq!(actor_at(&app, world, top), None);

    // The dirt goes first, so the door fits again.
    queue(&mut app, world).undo();
    assert!(matches!(
        event(&mut app, world),
        EditEvent::Undone(_, EditSummary { changed: 2, .. })
    ));
    app.update();
    let door_actor = actor_at(&app, world, bottom).expect("the door is back");
    assert_eq!(actor_at(&app, world, top), Some(door_actor));

    // Redo removes the door before writing the dirt.
    queue(&mut app, world).redo();
    event(&mut app, world);
    app.update();
    assert_eq!(get(&app, world, bottom), Some(dirt));
    assert_eq!(actor_at(&app, world, bottom), None);
    assert_eq!(actor_at(&app, world, top), None);
}

#[test]
fn a_64_cube_fill_applies_in_one_edit() {
    let mut app = application();
    let chunks: Vec<_> = BlockBox::from_corners(BlockPos::new(0, 0, 0), BlockPos::new(63, 63, 63))
        .chunks()
        .collect();
    let world = world_with_chunks(&mut app, &chunks);
    let dirt = block(&app, "dirt");
    let bounds = corners([0, 0, 0], [63, 63, 63]);
    let id = queue(&mut app, world).push(RegionModify::new(Cuboid(bounds), SingleBlock(dirt)));
    let start = Instant::now();
    let summary = applied(&mut app, world, id);
    println!("64³ fill applied in {:?}", start.elapsed());
    assert_eq!(
        summary,
        EditSummary {
            changed: 64 * 64 * 64,
            clipped: 0
        }
    );
    let start = Instant::now();
    queue(&mut app, world).undo();
    event(&mut app, world);
    println!("64³ undo applied in {:?}", start.elapsed());
}

#[cfg(feature = "sqlite")]
mod sqlite {
    use bones_cubed::sqlite::{RequestId, SqliteWorld, WorldFileEvent};
    use bones_cubed::world::bounds::WorldBounds;

    use super::*;

    fn temp_world(prefix: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("bones-cubed-{prefix}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("world.sqlite");
        (dir, path)
    }

    fn file(app: &mut App, world: Entity) -> Mut<'_, SqliteWorld> {
        app.world_mut().get_mut::<SqliteWorld>(world).unwrap()
    }

    fn file_event(app: &mut App, world: Entity) -> WorldFileEvent {
        let start = Instant::now();
        loop {
            app.update();
            if let Some(event) = file(app, world).poll() {
                return event;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "no world-file event"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn open(app: &mut App, path: &Path) -> Entity {
        let world = app
            .world_mut()
            .spawn((
                BWorld::default(),
                EditQueue::default(),
                SqliteWorld::open(path).unwrap(),
            ))
            .id();
        let WorldFileEvent::Opened(result) = file_event(app, world) else {
            panic!("expected open");
        };
        result.unwrap();
        world
    }

    fn expect(app: &mut App, world: Entity, id: RequestId) {
        match file_event(app, world) {
            WorldFileEvent::Saved(done, result) | WorldFileEvent::Unloaded(done, result)
                if done == id =>
            {
                result.unwrap()
            }
            other => panic!("unexpected world-file event: {other:?}"),
        }
    }

    #[test]
    fn edits_create_chunks_within_the_world_bounds() {
        let (dir, path) = temp_world("edit-create");
        let mut app = application();
        let world = open(&mut app, &path);
        let dirt = block(&app, "dirt");
        file(&mut app, world)
            .set_bounds(Some(WorldBounds::from_corners(
                ChunkPos::new(0, 0, 0),
                ChunkPos::new(1, 0, 0),
            )))
            .unwrap();
        // Three chunks along X; the third is outside the bounds.
        let bounds = corners([10, 0, 0], [40, 0, 0]);
        let id = queue(&mut app, world)
            .push(RegionModify::new(Cuboid(bounds), SingleBlock(dirt.clone())));
        assert_eq!(
            applied(&mut app, world, id),
            EditSummary {
                changed: 22,
                clipped: 9
            }
        );
        assert_eq!(count(&app, world, bounds, &dirt), 22);
        let chunk = app
            .world()
            .get::<BWorld>(world)
            .unwrap()
            .get_chunk(ChunkPos::new(1, 0, 0))
            .unwrap();
        assert!(
            app.world()
                .get::<bones_cubed::sqlite::Unsaved>(chunk)
                .is_some()
        );
        // The queue's chunk requests are not reported to the app.
        app.update();
        assert!(file(&mut app, world).poll().is_none());

        // With chunks locked, edits only reach loaded chunks.
        file(&mut app, world).set_chunks_locked(true).unwrap();
        let id = queue(&mut app, world)
            .push(RegionModify::single(BlockPos::new(0, 16, 0), dirt.clone()));
        assert_eq!(
            applied(&mut app, world, id),
            EditSummary {
                changed: 0,
                clipped: 1
            }
        );

        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn undo_reloads_unloaded_chunks() {
        let (dir, path) = temp_world("edit-undo-reload");
        let mut app = application();
        let world = open(&mut app, &path);
        let (dirt, air) = (block(&app, "dirt"), air(&app));
        let pos = BlockPos::new(3, 3, 3);
        let id = queue(&mut app, world).push(RegionModify::single(pos, dirt.clone()));
        assert_eq!(applied(&mut app, world, id).changed, 1);
        let save = file(&mut app, world).save_world();
        expect(&mut app, world, save);
        let unload = file(&mut app, world).unload(pos.chunk_pos());
        expect(&mut app, world, unload);
        assert_eq!(get(&app, world, pos), None);

        let id = queue(&mut app, world).undo();
        assert_eq!(
            event(&mut app, world),
            EditEvent::Undone(
                id,
                EditSummary {
                    changed: 1,
                    clipped: 0
                }
            )
        );
        assert_eq!(get(&app, world, pos), Some(air));

        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn a_limit_clips_writes_but_not_history() {
    let mut app = application();
    let world = world_with_chunks(&mut app, &[ChunkPos::new(0, 0, 0)]);
    let (door, dirt, air) = (door(&mut app), block(&app, "dirt"), air(&app));
    let all = corners([0, 0, 0], [7, 7, 7]);
    let limit = corners([0, 0, 0], [3, 3, 3]);
    queue(&mut app, world).set_limit(Some(limit));
    let id = queue(&mut app, world).push(RegionModify::new(Cuboid(all), SingleBlock(dirt.clone())));
    assert_eq!(
        applied(&mut app, world, id),
        EditSummary {
            changed: 64,
            clipped: 512 - 64
        }
    );
    assert_eq!(count(&app, world, all, &dirt), 64);
    assert_eq!(count(&app, world, limit, &dirt), 64);

    // A fixed actor must fit inside the limit.
    let id = queue(&mut app, world).push(PlaceFixedActor {
        anchor: BlockPos::new(5, 3, 0),
        block: door.clone(),
    });
    assert_eq!(applied(&mut app, world, id).changed, 0);
    let id = queue(&mut app, world).push(PlaceFixedActor {
        anchor: BlockPos::new(0, 3, 0),
        block: door,
    });
    assert_eq!(applied(&mut app, world, id).changed, 0);
    assert_eq!(queue(&mut app, world).undo_len(), 1);

    // Undo writes back outside a limit set later.
    queue(&mut app, world).set_limit(None);
    let id = queue(&mut app, world).push(RegionModify::new(Cuboid(all), SingleBlock(dirt.clone())));
    applied(&mut app, world, id);
    queue(&mut app, world).set_limit(Some(limit));
    queue(&mut app, world).undo();
    event(&mut app, world);
    assert_eq!(count(&app, world, all, &dirt), 64);
    assert_eq!(count(&app, world, all, &air), 512 - 64);
}
