use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use bevy::asset::io::memory::{Dir, MemoryAssetReader};
use bevy::asset::io::{AssetSourceBuilder, AssetSourceId};
use bevy::asset::{AssetPlugin, LoadState};
#[cfg(feature = "render")]
use bevy::ecs::system::RunSystemOnce;
#[cfg(feature = "render")]
use bevy::image::{CompressedImageFormats, ImageLoader};
#[cfg(feature = "render")]
use bevy::mesh::{MeshPlugin, VertexAttributeValues};
#[cfg(feature = "render")]
use bevy::picking::backend::{PointerHits, ray::RayMap};
use bevy::prelude::*;
#[cfg(feature = "render")]
use bones_cubed::block::BlockPlugin;
use bones_cubed::block::asset::{Block, BlockAssetLoader};
use bones_cubed::block::models::BlockModel;
#[cfg(feature = "render")]
use bones_cubed::tileset::TilesetPlugin;
#[cfg(feature = "render")]
use bones_cubed::tileset::material::{ATTRIBUTE_UV_LAYER, Tileset, UseTileset};
#[cfg(feature = "render")]
use bones_cubed::world::WorldPlugin;
#[cfg(feature = "render")]
use bones_cubed::world::chunk::BChunk;
#[cfg(feature = "render")]
use bones_cubed::world::param::BChunkWriter;
#[cfg(feature = "render")]
use bones_cubed::world::pos::{ChunkPos, LocalPos};
#[cfg(feature = "render")]
use bones_cubed::world::remesh::RenderedChunk;
#[cfg(feature = "render")]
use bones_cubed::world::world::BWorld;

#[test]
fn block_loader_reads_custom_properties_and_solidity_override() {
    let root = Dir::default();
    root.insert_asset_text(
        Path::new("test/blocks/barrier.block"),
        r#"Block(
            name: "Invisible Barrier",
            model: Empty,
            solid: true,
            properties: { "interaction": "barrier", "sound": "silent" },
        )"#,
    );

    let mut app = App::new();
    app.register_asset_source(
        AssetSourceId::Default,
        AssetSourceBuilder::new(move || Box::new(MemoryAssetReader { root: root.clone() })),
    )
    .add_plugins((MinimalPlugins, AssetPlugin::default()))
    .init_asset::<Block>()
    .init_asset_loader::<BlockAssetLoader>();

    let handle: Handle<Block> = app
        .world()
        .resource::<AssetServer>()
        .load("test/blocks/barrier.block");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.update();
        let world = app.world();
        if let Some(block) = world.resource::<Assets<Block>>().get(&handle) {
            assert!(matches!(block.model(), BlockModel::Empty));
            assert!(block.is_solid());
            assert_eq!(block.properties().len(), 2);
            assert_eq!(block.get_property("interaction"), Some("barrier"));
            assert_eq!(block.get_property("sound"), Some("silent"));
            assert_eq!(block.get_property("missing"), None);
            break;
        }
        let state = world.resource::<AssetServer>().load_state(handle.id());
        assert!(!matches!(state, LoadState::Failed(_)), "{state:?}");
        assert!(Instant::now() < deadline, "block did not load");
        thread::sleep(Duration::from_millis(2));
    }
}

#[cfg(feature = "render")]
#[test]
fn vase_and_cube_share_a_chunk_mesh_with_their_tileset_layers() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: format!("{}/assets", env!("CARGO_MANIFEST_DIR")),
            ..default()
        },
        ImagePlugin::default(),
        MeshPlugin,
        TilesetPlugin,
        BlockPlugin,
        WorldPlugin,
    ))
    .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
    .init_resource::<RayMap>()
    .add_message::<PointerHits>();

    let world = app.world_mut();
    let server = world.resource::<AssetServer>();
    let air: Handle<Block> = server.load("terrain/blocks/air.block");
    let dirt: Handle<Block> = server.load("terrain/blocks/dirt.block");
    let vase: Handle<Block> = server.load("terrain/blocks/vase.block");
    let mut chunk = BChunk::new(ChunkPos::default(), air.clone());
    chunk.set_block_unchecked(LocalPos::new(4, 3, 5), &dirt);
    chunk.set_block_unchecked(LocalPos::new(4, 4, 5), &vase);
    chunk.set_block_with_state_unchecked(LocalPos::new(7, 4, 5), &vase, 1);
    let parent = world.spawn(BWorld::default()).id();
    let chunk_id = world
        .spawn((chunk, RenderedChunk::default(), ChildOf(parent)))
        .id();

    let start = Instant::now();
    let (tileset, sub_mesh) = loop {
        app.update();
        let world = app.world();
        let server = world.resource::<AssetServer>();
        for handle in [&air, &dirt, &vase] {
            if let Some(LoadState::Failed(error)) = server.get_load_state(handle.id()) {
                panic!("{error}");
            }
        }
        let sub_meshes = world
            .get::<RenderedChunk>(chunk_id)
            .unwrap()
            .get_child_sub_meshes();
        if let Some((tileset, &sub_mesh)) = sub_meshes.iter().next()
            && world.resource::<Assets<Tileset>>().contains(tileset)
        {
            assert_eq!(sub_meshes.len(), 1);
            break (tileset.clone(), sub_mesh);
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "chunk mesh did not load"
        );
        thread::sleep(Duration::from_millis(2));
    };

    let world = app.world();
    let blocks = world.resource::<Assets<Block>>();
    let air = blocks.get(&air).unwrap();
    assert!(!air.is_solid());
    assert!(air.properties().is_empty());
    let dirt = blocks.get(&dirt).unwrap();
    assert!(dirt.is_solid());
    assert_eq!(dirt.get_property("surface"), Some("soil"));
    let vase_asset = blocks.get(&vase).unwrap();
    assert!(vase_asset.is_solid());
    assert_eq!(vase_asset.get_property("surface"), Some("ceramic"));

    let tilesets = world.resource::<Assets<Tileset>>();
    let tileset_asset = tilesets.get(&tileset).unwrap();
    let vase_layer = u32::from(tileset_asset.tile_index("vase").unwrap());
    let dirt_layer = u32::from(tileset_asset.tile_index("dirt").unwrap());
    assert_eq!(world.get::<UseTileset>(sub_mesh).unwrap().0, tileset);
    let mesh_handle = &world.get::<Mesh3d>(sub_mesh).unwrap().0;
    let meshes = world.resource::<Assets<Mesh>>();
    let mesh = meshes.get(mesh_handle).unwrap();
    let Some(VertexAttributeValues::Uint32(layers)) = mesh.attribute(ATTRIBUTE_UV_LAYER) else {
        panic!("chunk mesh is missing tileset layers");
    };
    let positions = mesh
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .unwrap()
        .as_float3()
        .unwrap();
    assert_eq!(positions.len(), layers.len());
    // The cube retains all six faces beside a non-occluding vase.
    assert_eq!(
        layers.iter().filter(|&&layer| layer == dirt_layer).count(),
        24
    );
    let vase_positions = |x: f32| {
        positions
            .iter()
            .zip(layers)
            .filter(move |(p, layer)| **layer == vase_layer && (x .. x + 1.0).contains(&p[0]))
            .map(|(p, _)| Vec3::from_array(*p))
            .collect::<Vec<_>>()
    };
    let first = vase_positions(4.0);
    let second = vase_positions(7.0);
    assert!(!first.is_empty());
    assert_eq!(first.len(), second.len());
    for (a, b) in first.into_iter().zip(second) {
        assert!((4.0 .. 5.0).contains(&a.y) && (5.0 .. 6.0).contains(&a.z));
        let rotated = Vec3::new(a.x + 3.0, 10.0 - a.z, a.y + 1.0);
        assert!(rotated.abs_diff_eq(b, 1e-5));
    }
    let indices = mesh.indices().unwrap();
    assert!(indices.iter().all(|i| i < positions.len()));
    assert!(indices.iter().any(|i| positions[i][0] > 7.0));

    let previous_mesh = mesh_handle.id();
    app.world_mut()
        .run_system_once(move |mut writer: BChunkWriter| {
            writer.chunk_mut(chunk_id).unwrap().set_block_with_state(
                LocalPos::new(7, 4, 5),
                &vase,
                2,
            );
        })
        .unwrap();
    app.update();
    assert_ne!(
        app.world().get::<Mesh3d>(sub_mesh).unwrap().0.id(),
        previous_mesh
    );
}
