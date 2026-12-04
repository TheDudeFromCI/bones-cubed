use bevy::asset::AssetPlugin;
use bevy::ecs::system::RunSystemOnce;
#[cfg(feature = "render")]
use bevy::mesh::MeshPlugin;
#[cfg(feature = "render")]
use bevy::picking::backend::PointerHits;
#[cfg(feature = "render")]
use bevy::picking::backend::ray::RayMap;
use bevy::prelude::*;
use bones_cubed::block::asset::Block;
use bones_cubed::block::models::BlockModel;
#[cfg(feature = "render")]
use bones_cubed::block::models::cube::CubeProperties;
#[cfg(feature = "render")]
use bones_cubed::block::models::culling::Culling;
#[cfg(feature = "render")]
use bones_cubed::block::models::face::FaceProperties;
use bones_cubed::world::WorldPlugin;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::fixed_actor::{FixedActor, FixedActorTypes};
use bones_cubed::world::param::{BChunkReader, BChunkWriter};
use bones_cubed::world::pos::BlockPos;
#[cfg(feature = "render")]
use bones_cubed::world::pos::{ChunkPos, LocalPos};
#[cfg(feature = "render")]
use bones_cubed::world::remesh::RenderedChunk;
use bones_cubed::world::world::BWorld;

fn test_app() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        #[cfg(feature = "render")]
        MeshPlugin,
        WorldPlugin,
    ))
    .init_asset::<Block>();
    #[cfg(feature = "render")]
    app.init_resource::<RayMap>().add_message::<PointerHits>();
    app
}

#[cfg(feature = "render")]
#[test]
fn world_block_access_updates_culling_and_dirty_state() {
    let mut app = test_app();
    let ecs = app.world_mut();
    let mut blocks = ecs.resource_mut::<Assets<Block>>();
    let air = blocks.add(Block::new("Air", BlockModel::Empty));
    let face = FaceProperties {
        texture_layer: 0,
        rotation: default(),
    };
    let stone = blocks.add(Block::new(
        "Stone",
        BlockModel::Cube(CubeProperties {
            tileset: Handle::default(),
            top_face: face,
            bottom_face: face,
            north_face: face,
            south_face: face,
            east_face: face,
            west_face: face,
        }),
    ));

    let pos = BlockPos::new(-2, 4, 5);
    let local = LocalPos::new(14, 4, 5);
    let neighbour = LocalPos::new(13, 4, 5);
    let missing = BlockPos::new(14, 4, 5);
    let world_entity = ecs.spawn(BWorld::default()).id();
    let mut chunk = BChunk::new(ChunkPos::new(-1, 0, 0), air.clone());
    chunk.set_block_unchecked(neighbour, &stone);
    let chunk_entity = ecs
        .spawn((ChildOf(world_entity), chunk, RenderedChunk::not_dirty()))
        .id();

    let placed = stone.clone();
    ecs.run_system_once(move |worlds: Query<&BWorld>, mut writer: BChunkWriter| {
        let world = worlds.get(world_entity).unwrap();
        assert_eq!(writer.set_block(world, missing, &placed), None);
        assert!(!writer.chunk_mut(chunk_entity).unwrap().is_dirty());
        assert_eq!(writer.set_block(world, pos, &placed), Some(()));
        assert!(writer.chunk_mut(chunk_entity).unwrap().is_dirty());
        writer.chunk_mut(chunk_entity).unwrap().set_dirty(false);
        assert_eq!(writer.set_block(world, pos, &placed), Some(()));
        assert!(!writer.chunk_mut(chunk_entity).unwrap().is_dirty());
    })
    .unwrap();
    ecs.run_system_once(move |worlds: Query<&BWorld>, reader: BChunkReader| {
        let world = worlds.get(world_entity).unwrap();
        assert_eq!(reader.get_block(world, missing), None);
        assert_eq!(reader.get_block(world, pos), Some(&stone));
        let chunk = reader.chunk(chunk_entity).unwrap();
        assert_eq!(chunk.get_block(local), &stone);
        assert_eq!(chunk.get_culling(local), Some(Culling::NEG_X));
        assert_eq!(chunk.get_culling(neighbour), Some(Culling::POS_X));
    })
    .unwrap();
}

#[test]
fn world_block_edit_clears_fixed_actor_across_chunks() {
    let mut app = test_app();
    let ecs = app.world_mut();
    let (air, replacement, marker) = ecs.resource_scope(|ecs, mut types: Mut<FixedActorTypes>| {
        let mut blocks = ecs.resource_mut::<Assets<Block>>();
        let air = blocks.add(Block::new("Air", BlockModel::Empty));
        let replacement = blocks.add(Block::new("Replacement", BlockModel::Empty));
        let marker =
            types.register_sized(&mut blocks, Handle::default(), "Door", UVec3::new(1, 2, 1));
        (air, replacement, marker)
    });

    let anchor = BlockPos::new(3, -1, 6);
    let top = BlockPos::new(3, 0, 6);
    let world_entity = ecs.spawn(BWorld::default()).id();
    let lower = ecs
        .spawn((
            ChildOf(world_entity),
            BChunk::new(anchor.chunk_pos(), air.clone()),
        ))
        .id();
    let upper = ecs
        .spawn((
            ChildOf(world_entity),
            BChunk::new(top.chunk_pos(), air.clone()),
        ))
        .id();

    let placement_air = air.clone();
    ecs.run_system_once(move |worlds: Query<&BWorld>, mut writer: BChunkWriter| {
        let world = worlds.get(world_entity).unwrap();
        assert!(writer.try_place_block(world, anchor, &marker, &placement_air));
        assert_eq!(writer.set_block(world, top, &marker), Some(()));
    })
    .unwrap();
    app.update();

    let ecs = app.world_mut();
    let actor = ecs
        .get::<BChunk>(lower)
        .unwrap()
        .get_fixed_actor(anchor.local_pos())
        .unwrap();
    assert!(ecs.get::<FixedActor>(actor).is_some());
    assert_eq!(
        ecs.get::<BChunk>(upper)
            .unwrap()
            .get_fixed_actor(top.local_pos()),
        Some(actor)
    );

    let placed = replacement.clone();
    ecs.run_system_once(move |worlds: Query<&BWorld>, mut writer: BChunkWriter| {
        assert_eq!(
            writer.set_block(worlds.get(world_entity).unwrap(), top, &placed),
            Some(())
        );
    })
    .unwrap();
    app.update();

    let ecs = app.world_mut();
    assert!(ecs.get_entity(actor).is_err());
    ecs.run_system_once(move |worlds: Query<&BWorld>, reader: BChunkReader| {
        let world = worlds.get(world_entity).unwrap();
        assert_eq!(reader.get_block(world, anchor), Some(&air));
        assert_eq!(reader.get_block(world, top), Some(&replacement));
        assert_eq!(
            reader
                .chunk(lower)
                .unwrap()
                .get_fixed_actor(anchor.local_pos()),
            None
        );
        assert_eq!(
            reader
                .chunk(upper)
                .unwrap()
                .get_fixed_actor(top.local_pos()),
            None
        );
    })
    .unwrap();
}
