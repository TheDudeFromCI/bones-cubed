use std::time::{Duration, Instant};

use bevy::asset::AssetPlugin;
use bevy::prelude::*;
use bones_cubed::BonesCubedPlugin;
use bones_cubed::tileset::Tileset;
use bones_cubed::world::pack::{ContentRegistry, Pack};

#[test]
fn sample_packs_load_and_register_the_rainbow_tileset() {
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
