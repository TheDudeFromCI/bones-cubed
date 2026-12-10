use std::time::{Duration, Instant};

use bevy::asset::AssetPlugin;
use bevy::prelude::*;
use bones_cubed::BonesCubedPlugin;
use bones_cubed::block::asset::Block;
use bones_cubed::block::shape::ShapeKind;
use bones_cubed::common::ContentId;
use bones_cubed::schematic::format::SchematicFile;
use bones_cubed::schematic::schematic::Schematic;
use bones_cubed::tileset::Tileset;
use bones_cubed::world::builtin::BuiltinContent;
use bones_cubed::world::pack::{ContentRegistry, Pack};

#[test]
fn sample_packs_register_rainbow_and_generic_brick_blocks() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/assets").into(),
            ..Default::default()
        },
        #[cfg(feature = "render")]
        bevy::image::ImagePlugin::default(),
        #[cfg(feature = "render")]
        bevy::mesh::MeshPlugin,
        #[cfg(feature = "gizmos")]
        bevy::gizmos::GizmoPlugin,
        BonesCubedPlugin,
    ));
    #[cfg(feature = "gizmos")]
    app.init_asset::<bevy::gizmos::GizmoAsset>();
    #[cfg(feature = "render")]
    {
        use bevy::image::{CompressedImageFormats, ImageLoader};
        use bevy::picking::backend::PointerHits;
        use bevy::picking::backend::ray::RayMap;
        use bevy::shader::ShaderLoader;

        app.init_asset::<StandardMaterial>()
            .init_asset::<Shader>()
            .init_asset_loader::<ShaderLoader>()
            .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
            .init_resource::<RayMap>()
            .add_message::<PointerHits>();
    }

    let server = app.world().resource::<AssetServer>().clone();
    let names = ["terrain", "placement", "house", "rainbow"];
    let packs = names.map(|name| server.load::<Pack>(format!("{name}/{name}.pack")));
    let start = Instant::now();
    loop {
        app.update();
        let registry = app.world().resource::<ContentRegistry>();
        if names.iter().all(|name| registry.contains_pack(name)) {
            let tileset = registry
                .handle(&"<tileset:rainbow:rainbow/rainbow>".parse().unwrap())
                .unwrap();
            let tilesets = app.world().resource::<Assets<Tileset>>();
            assert_eq!(
                tilesets
                    .get(tileset.id().typed())
                    .unwrap()
                    .tile_index("rainbow"),
                Some(0)
            );
            check_brick_shapes(app.world(), &packs[2]);
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "sample packs did not load: {:?}",
            packs
                .each_ref()
                .map(|pack| server.get_load_states(pack.id()))
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn check_brick_shapes(world: &World, pack: &Handle<Pack>) {
    let registry = world.resource::<ContentRegistry>();
    let packs = world.resource::<Assets<Pack>>();
    let pack = packs.get(pack).unwrap();
    assert_eq!(pack.name(), "house");
    let server = world.resource::<AssetServer>();
    let blocks = world.resource::<Assets<Block>>();
    let air = world.resource::<BuiltinContent>().air().clone();
    let mut schematic = Schematic::new(UVec3::new(6, 1, 1), air);
    let kinds = std::iter::once(None).chain(ShapeKind::ALL.map(Some));
    let mut ids = Vec::new();
    for (index, kind) in kinds.enumerate() {
        let suffix = kind.map_or_else(String::new, |shape| format!("#{}", shape.name()));
        let id: ContentId = format!("<block:house:brick{suffix}>").parse().unwrap();
        let handle = registry.handle(&id).unwrap().clone().typed::<Block>();
        assert_eq!(handle, server.load::<Block>(id.asset_path()));
        assert_eq!(registry.id(&handle), Some(&id));
        assert!(pack.blocks().contains(&handle));
        assert_eq!(blocks.get(&handle).unwrap().shape_kind(), kind);
        schematic.set_block_with_state(UVec3::new(index as u32, 0, 0), &handle, index as u16);
        ids.push(id);
    }
    let encoded = schematic.to_file(registry).unwrap().encode().unwrap();
    let file = SchematicFile::decode(&encoded).unwrap();
    assert_eq!(file.palette, ids);
    let restored = Schematic::from_file(&file, registry).unwrap();
    for (pos, block, state, _) in schematic.cells_with_states() {
        assert_eq!(restored.block_with_state(pos), Some((block, state)));
    }
}
