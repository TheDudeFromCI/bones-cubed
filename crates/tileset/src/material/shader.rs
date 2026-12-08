use std::sync::{Arc, Mutex};

use bevy::material::OpaqueRendererMethod;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup,
    CachedPipelineState,
    PipelineCache,
    PipelineDescriptor,
    RenderPipelineDescriptor,
    SpecializedMeshPipelineError,
};
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy::shader::{ShaderCacheError, ShaderDefVal, ShaderRef, ValidateShader};

use super::{DEFAULT_PREPASS_SHADER_PATH, TilesetMaterialSettings, set_vertex_layout};
use crate::Tileset;

const PIPELINE_LABEL: &str = "BonesCubed pack shader";

/// Tileset material for a WESL shader supplied by an asset pack.
#[derive(Debug, Default, Clone, Asset, TypePath, AsBindGroup)]
#[type_path = "bones_cubed::tileset::material"]
#[bind_group_data(ShaderHandle)]
pub struct ShaderTilesetMaterial {
    #[texture(0, dimension = "2d_array")]
    #[sampler(1)]
    texture: Handle<Image>,
    #[uniform(2)]
    time: f32,
    alpha_mode: AlphaMode,
    shader: Handle<Shader>,
}

impl ShaderTilesetMaterial {
    pub(crate) fn new(settings: TilesetMaterialSettings, shader: Handle<Shader>) -> Self {
        Self {
            texture: settings.texture,
            alpha_mode: settings.alpha_mode,
            time: 0.0,
            shader,
        }
    }

    /// The shader used for the main vertex and fragment passes.
    pub fn shader(&self) -> &Handle<Shader> {
        &self.shader
    }
}

// Bevy 0.20's pipeline descriptor needs a handle, and indexed AssetIds
// cannot be converted back into handles. Handles hash and compare by ID.
type ShaderHandle = Handle<Shader>;

impl From<&ShaderTilesetMaterial> for Handle<Shader> {
    fn from(material: &ShaderTilesetMaterial) -> Self {
        material.shader.clone()
    }
}

impl Material for ShaderTilesetMaterial {
    fn prepass_vertex_shader() -> ShaderRef {
        DEFAULT_PREPASS_SHADER_PATH.into()
    }

    fn prepass_fragment_shader() -> ShaderRef {
        DEFAULT_PREPASS_SHADER_PATH.into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        self.alpha_mode
    }

    fn opaque_render_method(&self) -> OpaqueRendererMethod {
        OpaqueRendererMethod::Forward
    }

    fn specialize(
        _: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        set_vertex_layout(descriptor, layout)?;
        // Bevy calls this callback for prepasses and shadow views as well.
        if !descriptor
            .vertex
            .shader_defs
            .contains(&ShaderDefVal::Bool("PREPASS_PIPELINE".into(), true))
        {
            let shader = key.bind_group_data;
            descriptor.vertex.shader = shader.clone();
            if let Some(fragment) = &mut descriptor.fragment {
                fragment.shader = shader;
            }
            descriptor.label = Some(PIPELINE_LABEL.into());
        }
        Ok(())
    }
}

#[derive(Default, Clone, Resource)]
struct FailedShaders(Arc<Mutex<HashSet<AssetId<Shader>>>>);

pub(crate) fn install(app: &mut App) {
    let failed = FailedShaders::default();
    app.insert_resource(failed.clone()).add_systems(
        Update,
        update_shaders.before(super::super::TilesetSystemSet::UpdateMaterialReference),
    );
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        render
            .insert_resource(failed)
            .add_systems(Render, check_pipelines.in_set(RenderSystems::Cleanup));
    }
}

fn check_pipelines(cache: Res<PipelineCache>, failed: Res<FailedShaders>) {
    let mut completed = HashMap::new();
    let mut failed = failed.0.lock().unwrap();
    for pipeline in cache.pipelines() {
        let PipelineDescriptor::RenderPipelineDescriptor(descriptor) = &pipeline.descriptor else {
            continue;
        };
        if descriptor.label.as_deref() != Some(PIPELINE_LABEL) {
            continue;
        }
        let shader = descriptor.vertex.shader.id();
        if matches!(
            pipeline.state,
            CachedPipelineState::Err(
                ShaderCacheError::ProcessShaderError(_)
                    | ShaderCacheError::CreateShaderModule(_)
                    | ShaderCacheError::ShaderImportNotYetAvailable
            )
        ) {
            failed.insert(shader);
        }
        *completed.entry(shader).or_insert(true) &=
            matches!(pipeline.state, CachedPipelineState::Ok(_));
    }
    // A shader can have more than one pipeline variant. A successful reload
    // must repair all variants that have already been requested.
    failed.retain(|shader| !completed.get(shader).copied().unwrap_or(false));
}

fn update_shaders(
    failed: Res<FailedShaders>,
    time: Res<Time>,
    mut shaders: Option<ResMut<Assets<Shader>>>,
    mut materials: ResMut<Assets<ShaderTilesetMaterial>>,
    mut tilesets: ResMut<Assets<Tileset>>,
) {
    let seconds = time.elapsed_secs();
    for (_, material) in materials.iter_mut() {
        material.time = seconds;
        if let Some(shaders) = shaders.as_mut()
            && let Some(shader) = shaders.get(&material.shader)
            && matches!(shader.validate_shader, ValidateShader::Disabled)
        {
            shaders.get_mut(&material.shader).unwrap().validate_shader = ValidateShader::Enabled;
        }
    }

    let failed = failed.0.lock().unwrap();
    let changed: Vec<_> = tilesets
        .iter()
        .filter_map(|(id, tileset)| {
            let (shader_material, using_fallback) = tileset.pack_shader()?;
            let material = materials.get(shader_material)?;
            let use_fallback = failed.contains(&material.shader.id());
            (use_fallback != using_fallback).then_some((id, use_fallback))
        })
        .collect();
    drop(failed);
    for (id, use_fallback) in changed {
        let mut tileset = tilesets.get_mut(id).unwrap();
        if use_fallback {
            warn!(
                "Tileset '{}' could not use shader '{}', using the default material",
                tileset.name(),
                tileset.material_name(),
            );
        }
        tileset.set_pack_shader_fallback(use_fallback);
    }
}
