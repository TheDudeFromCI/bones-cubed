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
pub(crate) mod shader;
pub use shader::ShaderTilesetMaterial;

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

    /// How strongly side and bottom faces are dimmed. See
    /// [`DefaultTilesetMaterial::with_face_shading`].
    pub face_shading: f32,
}

/// The default tileset material, which uses the default tileset shader and
/// prepass shader.
#[derive(Debug, Clone, Asset, TypePath, AsBindGroup)]
#[type_path = "bones_cubed::tileset::material"]
#[uniform(2, TilesetSurface)]
pub struct DefaultTilesetMaterial {
    /// The tileset texture image of the material.
    #[texture(0, dimension = "2d_array")]
    #[sampler(1)]
    texture: Handle<Image>,

    /// The alpha mode of the material.
    alpha_mode: AlphaMode,

    /// How strongly side and bottom faces are dimmed.
    face_shading: f32,
}

impl Default for DefaultTilesetMaterial {
    fn default() -> Self {
        Self {
            texture: Handle::default(),
            alpha_mode: AlphaMode::default(),
            face_shading: 1.0,
        }
    }
}

#[derive(ShaderType)]
struct TilesetSurface {
    flags: u32,
    alpha_cutoff: f32,
    face_shading: f32,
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
            face_shading: material.face_shading,
        }
    }
}

impl DefaultTilesetMaterial {
    /// Copies the material's texture binding with a different alpha mode.
    /// A blended mesh can set opacity through its vertex colors.
    #[must_use]
    pub fn with_alpha_mode(mut self, alpha_mode: AlphaMode) -> Self {
        self.alpha_mode = alpha_mode;
        self
    }

    /// Copies the material with a different face shading strength.
    ///
    /// Face shading dims faces by the direction of their untransformed normal,
    /// after lighting, so neighbouring cube faces stay distinct. At 1.0, top
    /// faces keep their colour, ±X faces are multiplied by 0.9, ±Z faces by
    /// 0.8 and bottom faces by 0.7. The dimming scales linearly with the
    /// strength: 0.5 gives 0.85 for bottom faces, 2.0 gives 0.4, and 0.0 turns
    /// face shading off. Results below 0 are clamped to 0.
    ///
    /// Skinned meshes, such as actors, use their posed world normal instead,
    /// because the untransformed normal does not follow the animation.
    #[must_use]
    pub fn with_face_shading(mut self, strength: f32) -> Self {
        self.face_shading = strength;
        self
    }

    /// The texture array the material samples.
    pub fn texture(&self) -> &Handle<Image> {
        &self.texture
    }

    /// The face shading strength. See [`Self::with_face_shading`].
    pub fn face_shading(&self) -> f32 {
        self.face_shading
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
        let mut shader_defs = vec!["DEFAULT_TILESET_MATERIAL".into()];
        let mut attributes = vec![
            Mesh::ATTRIBUTE_POSITION.at_shader_location(0),
            Mesh::ATTRIBUTE_NORMAL.at_shader_location(1),
            Mesh::ATTRIBUTE_UV_0.at_shader_location(2),
        ];
        // Chunk meshes have every attribute. Actor meshes have no layer or
        // colour, and carry joints instead.
        if layout.0.contains(ATTRIBUTE_UV_LAYER) {
            shader_defs.push("TILESET_VERTEX_LAYER".into());
            attributes.push(ATTRIBUTE_UV_LAYER.at_shader_location(3));
        }
        if layout.0.contains(Mesh::ATTRIBUTE_COLOR) {
            shader_defs.push("TILESET_VERTEX_COLOR".into());
            attributes.push(Mesh::ATTRIBUTE_COLOR.at_shader_location(4));
        }
        // Bevy adds the `SKINNED` shader def and the joint bind group when
        // the mesh has both joint attributes.
        if layout.0.contains(Mesh::ATTRIBUTE_JOINT_INDEX)
            && layout.0.contains(Mesh::ATTRIBUTE_JOINT_WEIGHT)
        {
            attributes.push(Mesh::ATTRIBUTE_JOINT_INDEX.at_shader_location(5));
            attributes.push(Mesh::ATTRIBUTE_JOINT_WEIGHT.at_shader_location(6));
        }
        descriptor.vertex.buffers = vec![layout.0.get_layout(&attributes)?];

        // Custom materials can reuse the prepass without binding
        // TilesetSurface.
        descriptor
            .vertex
            .shader_defs
            .extend(shader_defs.iter().cloned());
        if let Some(fragment) = &mut descriptor.fragment {
            fragment.shader_defs.extend(shader_defs);
        }
        Ok(())
    }
}

fn set_vertex_layout(
    descriptor: &mut RenderPipelineDescriptor,
    layout: &MeshVertexBufferLayoutRef,
) -> Result<(), SpecializedMeshPipelineError> {
    descriptor.vertex.buffers = vec![layout.0.get_layout(&[
        Mesh::ATTRIBUTE_POSITION.at_shader_location(0),
        Mesh::ATTRIBUTE_NORMAL.at_shader_location(1),
        Mesh::ATTRIBUTE_UV_0.at_shader_location(2),
        ATTRIBUTE_UV_LAYER.at_shader_location(3),
        Mesh::ATTRIBUTE_COLOR.at_shader_location(4),
    ])?];
    Ok(())
}

impl TilesetMaterial for DefaultTilesetMaterial {
    fn init(settings: TilesetMaterialSettings) -> Self {
        Self {
            texture: settings.texture,
            alpha_mode: settings.alpha_mode,
            face_shading: settings.face_shading,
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

/// Keep the material in sync when either the reference or the tileset changes.
pub(super) fn update_tileset_material<M: Material>(
    tilesets: Res<Assets<Tileset>>,
    query: Query<(Entity, &UseTileset, Option<&MeshMaterial3d<M>>)>,
    mut commands: Commands,
) {
    for (entity, use_tileset, current) in &query {
        let Some(tileset) = tilesets.get(&use_tileset.0) else {
            // tileset still loading
            continue;
        };

        let expected = tileset.material();
        if expected.type_id() == std::any::TypeId::of::<M>() {
            if current.is_none_or(|material| &material.0 != expected) {
                commands
                    .entity(entity)
                    .insert(MeshMaterial3d(expected.clone().typed::<M>()));
            }
        } else if current.is_some() {
            commands.entity(entity).remove::<MeshMaterial3d<M>>();
        }
    }
}

/// Removes the material from entities that stopped using a tileset. Entities
/// that never had a [`UseTileset`], such as actors, keep their material.
pub(super) fn remove_tileset_material<M: Material>(
    mut commands: Commands,
    mut removed: RemovedComponents<UseTileset>,
    query: Query<(), (With<MeshMaterial3d<M>>, Without<UseTileset>)>,
) {
    for entity in removed.read() {
        if query.contains(entity) {
            commands.entity(entity).remove::<MeshMaterial3d<M>>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_entities_that_stop_using_a_tileset_lose_their_material() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Tileset>()
            .init_asset::<DefaultTilesetMaterial>()
            .add_systems(Update, remove_tileset_material::<DefaultTilesetMaterial>);
        let material = app
            .world_mut()
            .resource_mut::<Assets<DefaultTilesetMaterial>>()
            .add(DefaultTilesetMaterial::default());
        // An actor sets the material directly, without a tileset.
        let actor = app.world_mut().spawn(MeshMaterial3d(material.clone())).id();
        let chunk = app
            .world_mut()
            .spawn((
                UseTileset(Handle::default()),
                MeshMaterial3d(material.clone()),
            ))
            .id();
        app.update();
        app.world_mut().entity_mut(chunk).remove::<UseTileset>();
        app.update();

        let world = app.world();
        assert!(
            world
                .get::<MeshMaterial3d<DefaultTilesetMaterial>>(actor)
                .is_some()
        );
        assert!(
            world
                .get::<MeshMaterial3d<DefaultTilesetMaterial>>(chunk)
                .is_none()
        );
    }
}
