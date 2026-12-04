use std::thread;
use std::time::{Duration, Instant};

use bevy::asset::{AssetPlugin, LoadState};
use bevy::image::{CompressedImageFormats, ImageLoader};
use bevy::mesh::{MeshPlugin, VertexAttributeValues};
use bevy::picking::backend::{PointerHits, ray::RayMap};
use bevy::prelude::*;
use bones_cubed::block::BlockPlugin;
use bones_cubed::block::asset::Block;
use bones_cubed::tileset::TilesetPlugin;
use bones_cubed::tileset::material::{ATTRIBUTE_UV_LAYER, Tileset, UseTileset};
use bones_cubed::world::WorldPlugin;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::pos::{ChunkPos, LocalPos};
use bones_cubed::world::remesh::RenderedChunk;
use bones_cubed::world::world::BWorld;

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
    let air: Handle<Block> = server.load("blocks/air.block");
    let dirt: Handle<Block> = server.load("blocks/dirt.block");
    let vase: Handle<Block> = server.load("blocks/vase.block");
    let mut chunk = BChunk::new(ChunkPos::default(), air.clone());
    chunk.set_block_unchecked(LocalPos::new(4, 3, 5), &dirt);
    chunk.set_block_unchecked(LocalPos::new(4, 4, 5), &vase);
    chunk.set_block_unchecked(LocalPos::new(7, 4, 5), &vase);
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
        assert!(start.elapsed() < Duration::from_secs(5), "chunk mesh did not load");
        thread::sleep(Duration::from_millis(2));
    };

    let world = app.world();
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
        assert!((a + 3.0 * Vec3::X).abs_diff_eq(b, 1e-5));
    }
    let indices = mesh.indices().unwrap();
    assert!(indices.iter().all(|i| i < positions.len()));
    assert!(indices.iter().any(|i| positions[i][0] > 7.0));
}
