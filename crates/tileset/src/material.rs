use std::any::TypeId;

use bevy::asset::AsAssetId;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey, StandardMaterialFlags};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup,
    RenderPipelineDescriptor,
    ShaderType,
    SpecializedMeshPipelineError,
};
use bevy::shader::ShaderRef;
pub use bones_cubed_common::mesh::ATTRIBUTE_UV_LAYER;

pub use crate::Tileset;

/// The default shader path for tilesets.
pub const DEFAULT_SHADER_PATH: &str = "embedded://bones_cubed/tileset/shader.wesl";

/// The default prepass shader path for tilesets.
pub const DEFAULT_PREPASS_SHADER_PATH: &str = "embedded://bones_cubed/tileset/prepass.wesl";

/// A trait for defining tileset materials.
pub trait TilesetMaterial: Material + Default {
    /// Initialize the material with the given settings.
    ///
    /// This is called from the
    /// [`TilesetLoader`](crate::asset::TilesetLoader) based of the
    /// settings provided in the file.
    fn init(settings: TilesetMaterialSettings) -> Self;

    /// Get the unique name of the tileset material. This is used to verify that
    /// the correct material type is used for a tileset, and to provide better
    /// error messages when the material type is incorrect.
    fn name() -> &'static str;
}

/// The settings for initializing a tileset material, which is used to create a
/// tileset material from the properties in a `.tiles` file.
#[derive(Debug, Clone)]
pub struct TilesetMaterialSettings {
    /// The tileset texture image of the material.
    pub texture: Handle<Image>,

    /// The alpha mode of the material.
    pub alpha_mode: AlphaMode,
}

/// The default tileset material, which uses the default tileset shader and
/// prepass shader.
#[derive(Debug, Default, Clone, Asset, TypePath, AsBindGroup)]
#[type_path = "bones_cubed::tileset::material"]
#[uniform(2, TilesetSurface)]
pub struct DefaultTilesetMaterial {
    /// The tileset texture image of the material.
    #[texture(0, dimension = "2d_array")]
    #[sampler(1)]
    texture: Handle<Image>,

    /// The alpha mode of the material.
    alpha_mode: AlphaMode,
}

#[derive(ShaderType)]
struct TilesetSurface {
    flags: u32,
    alpha_cutoff: f32,
}

impl From<&DefaultTilesetMaterial> for TilesetSurface {
    fn from(material: &DefaultTilesetMaterial) -> Self {
        use StandardMaterialFlags as Flags;

        let alpha_flag = match material.alpha_mode {
            AlphaMode::Opaque => Flags::ALPHA_MODE_OPAQUE,
            AlphaMode::Mask(_) => Flags::ALPHA_MODE_MASK,
            AlphaMode::Blend => Flags::ALPHA_MODE_BLEND,
            AlphaMode::Premultiplied => Flags::ALPHA_MODE_PREMULTIPLIED,
            AlphaMode::Add => Flags::ALPHA_MODE_ADD,
            AlphaMode::Multiply => Flags::ALPHA_MODE_MULTIPLY,
            AlphaMode::AlphaToCoverage => Flags::ALPHA_MODE_ALPHA_TO_COVERAGE,
        };
        let alpha_cutoff = match material.alpha_mode {
            AlphaMode::Mask(cutoff) => cutoff,
            _ => 0.5,
        };
        Self {
            flags: (Flags::FOG_ENABLED | alpha_flag).bits(),
            alpha_cutoff,
        }
    }
}

impl Material for DefaultTilesetMaterial {
    fn vertex_shader() -> ShaderRef {
        DEFAULT_SHADER_PATH.into()
    }

    fn fragment_shader() -> ShaderRef {
        DEFAULT_SHADER_PATH.into()
    }

    fn prepass_vertex_shader() -> ShaderRef {
        DEFAULT_PREPASS_SHADER_PATH.into()
    }

    fn prepass_fragment_shader() -> ShaderRef {
        DEFAULT_PREPASS_SHADER_PATH.into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        self.alpha_mode
    }

    fn specialize(
        _: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        _: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        let vertex_layout = layout.0.get_layout(&[
            Mesh::ATTRIBUTE_POSITION.at_shader_location(0),
            Mesh::ATTRIBUTE_NORMAL.at_shader_location(1),
            Mesh::ATTRIBUTE_UV_0.at_shader_location(2),
            ATTRIBUTE_UV_LAYER.at_shader_location(3),
            Mesh::ATTRIBUTE_COLOR.at_shader_location(4),
        ])?;
        descriptor.vertex.buffers = vec![vertex_layout];
        // Custom materials can reuse the prepass without binding
        // TilesetSurface.
        descriptor
            .vertex
            .shader_defs
            .push("DEFAULT_TILESET_MATERIAL".into());
        if let Some(fragment) = &mut descriptor.fragment {
            fragment.shader_defs.push("DEFAULT_TILESET_MATERIAL".into());
        }
        Ok(())
    }
}

impl TilesetMaterial for DefaultTilesetMaterial {
    fn init(settings: TilesetMaterialSettings) -> Self {
        Self {
            texture: settings.texture,
            alpha_mode: settings.alpha_mode,
        }
    }

    fn name() -> &'static str {
        "default"
    }
}

/// A component for entities that use a tileset, which stores the handle to the
/// tileset asset.
#[derive(Debug, Clone, Component, Reflect)]
#[type_path = "bones_cubed::tileset::material"]
pub struct UseTileset(pub Handle<Tileset>);

impl AsAssetId for UseTileset {
    type Asset = Tileset;

    fn as_asset_id(&self) -> AssetId<Self::Asset> {
        self.0.id()
    }
}

/// Applies tileset materials to the entities that are currently missing the
/// correct material.
pub(super) fn apply_tileset_material<M: TilesetMaterial>(
    mut type_id_cache: Local<Option<TypeId>>,
    tilesets: Res<Assets<Tileset>>,
    missing_material: Query<(Entity, &UseTileset), Without<MeshMaterial3d<M>>>,
    mut commands: Commands,
) {
    if type_id_cache.is_none() {
        *type_id_cache = Some(TypeId::of::<M>());
    }

    for (entity, use_tileset) in &missing_material {
        let Some(tileset) = tilesets.get(&use_tileset.0) else {
            // tileset still loading
            continue;
        };

        if tileset.material().type_id() != type_id_cache.unwrap() {
            // Wrong material type.
            continue;
        }

        let material_handle = tileset.material().clone().typed::<M>();
        commands
            .entity(entity)
            .insert(MeshMaterial3d(material_handle));
    }
}

pub(super) fn update_tileset_material<M: TilesetMaterial>(
    mut type_id_cache: Local<Option<TypeId>>,
    tilesets: Res<Assets<Tileset>>,
    mut query: Query<(Entity, &UseTileset), Changed<UseTileset>>,
    mut commands: Commands,
) {
    if type_id_cache.is_none() {
        *type_id_cache = Some(TypeId::of::<M>());
    }

    for (entity, use_tileset) in &mut query {
        let Some(tileset) = tilesets.get(&use_tileset.0) else {
            // tileset still loading
            continue;
        };

        if tileset.material().type_id() != type_id_cache.unwrap() {
            commands.entity(entity).remove::<MeshMaterial3d<M>>();
        } else {
            let material_handle = tileset.material().clone().typed::<M>();
            commands
                .entity(entity)
                .insert(MeshMaterial3d(material_handle));
        }
    }
}

pub(super) fn remove_tileset_material<M: TilesetMaterial>(
    mut commands: Commands,
    query: Query<Entity, (With<MeshMaterial3d<M>>, Without<UseTileset>)>,
) {
    for entity in query.iter() {
        commands.entity(entity).remove::<MeshMaterial3d<M>>();
    }
}
