//! Ray casts against fixed actors whose models have loaded.
#![cfg(feature = "render")]

use std::thread;
use std::time::{Duration, Instant};

use bevy::asset::AssetPlugin;
use bevy::ecs::system::RunSystemOnce;
use bevy::image::{CompressedImageFormats, ImageLoader};
use bevy::mesh::MeshPlugin;
use bevy::picking::backend::PointerHits;
use bevy::picking::backend::ray::RayMap;
use bevy::prelude::*;
use bones_cubed::BonesCubedPlugin;
use bones_cubed::actor::asset::Actor;
use bones_cubed::actor::blockbench::BlockbenchModel;
use bones_cubed::block::asset::Block;
use bones_cubed::block::models::BlockModel;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::fixed_actor::FixedActorTypes;
use bones_cubed::world::param::BChunkWriter;
use bones_cubed::world::pos::{BlockFace, BlockPos, ChunkPos};
use bones_cubed::world::raycast::{BRayCast, RayCastMode, RayCastSettings, RayTarget};
use bones_cubed::world::world::BWorld;

fn app() -> App {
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
        .add_message::<PointerHits>();
    app
}

/// The rest bounds of an actor's model, once it has loaded.
fn model_bounds(world: &World, actor: &Handle<Actor>) -> Option<(Vec3, Vec3)> {
    let model = world.resource::<Assets<Actor>>().get(actor)?.model();
    world
        .resource::<Assets<BlockbenchModel>>()
        .get(model)?
        .rest_bounds()
}

#[test]
fn shape_mode_tests_fixed_actors_against_their_model() {
    let mut app = app();
    let door = app
        .world()
        .resource::<AssetServer>()
        .load::<Actor>("placement/actors/door.actor");
    let start = Instant::now();
    let bounds = loop {
        app.update();
        if let Some(bounds) = model_bounds(app.world(), &door) {
            break bounds;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "door assets did not finish loading"
        );
        thread::sleep(Duration::from_millis(2));
    };
    // The door is a thin panel along the north edge of its 1x2x1 cell.
    let (min, max) = bounds;
    assert!(max.z - min.z < 0.5, "{bounds:?}");

    let (air, stone, marker) =
        app.world_mut()
            .resource_scope(|world, mut types: Mut<FixedActorTypes>| {
                let mut blocks = world.resource_mut::<Assets<Block>>();
                let air = blocks.add(Block::new("Air", BlockModel::Empty));
                let stone = blocks.add(Block::new("Stone", cube_model()));
                let marker =
                    types.register_sized(&mut blocks, door.clone(), "Door", UVec3::new(1, 2, 1));
                (air, stone, marker)
            });
    let world = app.world_mut().spawn(BWorld::default()).id();
    let chunk = app
        .world_mut()
        .spawn((
            ChildOf(world),
            BChunk::new(ChunkPos::new(0, 0, 0), air.clone()),
        ))
        .id();
    let anchor = BlockPos::new(5, 1, 5);
    app.world_mut()
        .run_system_once(move |mut writer: BChunkWriter| {
            let mut chunk = writer.chunk_mut(chunk).unwrap();
            assert!(chunk.try_place_block(anchor.local_pos(), &marker, &air));
            chunk.set_block(BlockPos::new(5, 0, 5).local_pos(), &stone);
        })
        .unwrap();
    app.update();
    let actor = app
        .world()
        .get::<BChunk>(chunk)
        .unwrap()
        .get_fixed_actor(anchor.local_pos())
        .unwrap();
    let mut cast = |ray: Ray3d, mode: RayCastMode| {
        let settings = RayCastSettings::default().with_mode(mode);
        app.world_mut()
            .run_system_once(move |raycast: BRayCast| {
                raycast.cast_ray(world, ray, &settings).unwrap()
            })
            .unwrap()
    };

    // From the south, grid mode stops at the cell and shape mode at the
    // panel, a quarter block in.
    let north = Ray3d::new(Vec3::new(5.5, 1.5, 0.5), Dir3::Z);
    let grid = cast(north, RayCastMode::Grid);
    assert_eq!(grid[0].target, RayTarget::FixedActor(actor));
    assert!((grid[0].distance - 4.5).abs() < 1e-4);
    let shape = cast(north, RayCastMode::Shape);
    assert_eq!(shape[0].target, RayTarget::FixedActor(actor));
    assert_eq!(shape[0].pos, anchor);
    assert_eq!(shape[0].face, BlockFace::South);
    // The model is turned half a turn, so its back (`-max.z`) faces south.
    assert!(
        (shape[0].point.z - (5.5 - max.z)).abs() < 1e-4,
        "{:?}",
        shape[0]
    );

    // From above, in front of the panel, shape mode reaches the floor.
    let down = Ray3d::new(Vec3::new(5.5, 8.0, 5.3), Dir3::NEG_Y);
    let grid = cast(down, RayCastMode::Grid);
    assert_eq!(grid[0].target, RayTarget::FixedActor(actor));
    assert_eq!(grid[0].pos, BlockPos::new(5, 2, 5));
    let shape = cast(down, RayCastMode::Shape);
    assert_eq!(shape[0].pos, BlockPos::new(5, 0, 5));
    assert!(matches!(shape[0].target, RayTarget::Block { .. }));
}

fn cube_model() -> BlockModel {
    use bones_cubed::block::models::cube::CubeProperties;
    use bones_cubed::block::models::face::{FaceProperties, TextureRotation};
    let face = FaceProperties {
        texture_layer: 0,
        rotation: TextureRotation::identity(),
    };
    BlockModel::Cube(CubeProperties {
        tileset: Handle::default(),
        top_face: face,
        bottom_face: face,
        north_face: face,
        south_face: face,
        east_face: face,
        west_face: face,
    })
}
