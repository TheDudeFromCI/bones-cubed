//! This module implement the tileset system, which is responsible for loading
//! and managing tilesets in the game. A tileset is a collection of textures
//! that can be used to render block models.
//!
//! While a world can contain multiple tilesets, each block may only be
//! associated with one tileset. In addition, blocks from multiple tilesets will
//! always generate as separate meshes. However, using a single, large tileset
//! may result in lots of unused textures taking up memory, so finding a balance
//! between the number of tilesets and the number of textures in each tileset is
//! important for performance.

#[cfg(feature = "render")]
use bevy::asset::io::embedded::{EmbeddedAssetRegistry, watched_path};
#[cfg(feature = "render")]
use bevy::asset::{AssetPath, LoadContext};
#[cfg(feature = "render")]
use bevy::platform::collections::HashMap;
use bevy::prelude::*;

#[cfg(feature = "render")]
use crate::asset::MaterialInitializer;
#[cfg(feature = "render")]
use crate::material::{DEFAULT_PREPASS_SHADER_PATH, DEFAULT_SHADER_PATH, TilesetMaterial};

#[cfg(feature = "render")]
pub mod asset;
mod filelayout;
mod tileset;
pub use tileset::Tileset;

#[cfg(not(feature = "render"))]
mod headless;
#[cfg(not(feature = "render"))]
pub mod material {
    pub use crate::Tileset;
}
#[cfg(feature = "render")]
pub mod material;

/// The main plugin for the tileset system.
pub struct TilesetPlugin;
impl Plugin for TilesetPlugin {
    fn build(&self, app: &mut App) {
        #[cfg(feature = "render")]
        {
            app.register_tileset_material::<material::DefaultTilesetMaterial>();

            let constructor = app
                .world_mut()
                .remove_resource::<TilesetMaterialConstructor>()
                .unwrap();

            app.init_asset::<material::Tileset>()
                .register_asset_loader(asset::TilesetLoader {
                    materials: constructor.materials,
                });
        }

        #[cfg(not(feature = "render"))]
        app.init_asset::<Tileset>()
            .init_asset_loader::<headless::TilesetLoader>();
    }
}

#[cfg(feature = "render")]
pub trait RegisterTilesetMaterialExt {
    fn register_tileset_material<M>(&mut self) -> &mut Self
    where
        M: TilesetMaterial,
        MaterialPlugin<M>: Plugin;
}

#[cfg(feature = "render")]
impl RegisterTilesetMaterialExt for App {
    fn register_tileset_material<M>(&mut self) -> &mut Self
    where
        M: TilesetMaterial,
        MaterialPlugin<M>: Plugin,
    {
        if !self.get_added_plugins::<TilesetPlugin>().is_empty() {
            panic!("Tileset materials must be registered before adding the TilesetPlugin!");
        }

        if let Some(mut constructor) = self
            .world_mut()
            .get_resource_mut::<TilesetMaterialConstructor>()
        {
            constructor.add_material::<M>();
        } else {
            // Bevy loads material shaders when the first material plugin is
            // added.
            let embedded = self.world().resource::<EmbeddedAssetRegistry>();
            for (file, path, bytes) in [
                (
                    "shader.wesl",
                    DEFAULT_SHADER_PATH,
                    include_bytes!("shader.wesl").as_slice(),
                ),
                (
                    "prepass.wesl",
                    DEFAULT_PREPASS_SHADER_PATH,
                    include_bytes!("prepass.wesl").as_slice(),
                ),
            ] {
                embedded.insert_asset(
                    watched_path(file!(), file),
                    AssetPath::parse(path).path(),
                    bytes,
                );
            }

            let mut constructor = TilesetMaterialConstructor::default();
            constructor.add_material::<M>();
            self.insert_resource(constructor);
        }

        self.add_plugins(MaterialPlugin::<M>::default())
            .add_systems(
                Update,
                (
                    material::apply_tileset_material::<M>
                        .in_set(TilesetSystemSet::UpdateMaterialReference),
                    material::update_tileset_material::<M>
                        .in_set(TilesetSystemSet::UpdateMaterialReference),
                    material::remove_tileset_material::<M>
                        .in_set(TilesetSystemSet::UpdateMaterialReference),
                ),
            )
    }
}

/// System sets for the tileset plugin.
#[cfg(feature = "render")]
#[derive(Debug, SystemSet, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TilesetSystemSet {
    /// Update the material reference of entities using tilesets.
    UpdateMaterialReference,
}

#[cfg(feature = "render")]
#[derive(Default, Resource)]
struct TilesetMaterialConstructor {
    materials: HashMap<Box<str>, MaterialInitializer>,
}

#[cfg(feature = "render")]
impl TilesetMaterialConstructor {
    /// Adds a material to the constructor, allowing it to be used in tileset
    /// files.
    pub fn add_material<M: TilesetMaterial + 'static>(&mut self) {
        if self.materials.contains_key(M::name()) {
            panic!(
                "A material with the name '{}' is already registered!",
                M::name()
            );
        }

        let init = Box::new(|settings, ctx: &mut LoadContext<'_>| {
            let material = M::init(settings);
            ctx.add_labeled_asset("material".to_owned(), material)
                .untyped()
        });
        self.materials.insert(M::name().into(), init);
    }
}
