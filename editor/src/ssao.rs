//! Stronger screen space ambient occlusion for the world view.
//!
//! Bevy's SSAO has no strength setting, so the editor replaces Bevy's SSAO
//! shader with a copy that darkens occlusion more (see `ssao.wesl`). The SSAO
//! pass writes one occlusion texture that every material reads, so the change
//! applies equally to tileset blocks, actors and pack materials.

use std::path::{Path, PathBuf};

use bevy::asset::io::embedded::EmbeddedAssetRegistry;
use bevy::pbr::ScreenSpaceAmbientOcclusion;
use bevy::prelude::*;

/// Where `bevy_pbr` embeds its SSAO shader. Bevy's SSAO pipeline loads the
/// shader from this path when the renderer starts.
const BEVY_SSAO_SHADER_PATH: &str = "bevy_pbr/ssao/ssao.wesl";

/// Replaces Bevy's SSAO shader with the editor's copy. Add it after
/// `DefaultPlugins`, so it overwrites the shader Bevy embedded.
pub(crate) fn plugin(app: &mut App) {
    app.world()
        .resource::<EmbeddedAssetRegistry>()
        .insert_asset(
            PathBuf::new(),
            Path::new(BEVY_SSAO_SHADER_PATH),
            include_bytes!("ssao.wesl").as_slice(),
        );
}

/// The SSAO settings for the world camera. A wider radius and thickness than
/// Bevy's defaults spread the occlusion further from where blocks meet.
pub(crate) fn settings() -> ScreenSpaceAmbientOcclusion {
    ScreenSpaceAmbientOcclusion {
        radius: 1.5,
        constant_object_thickness: 0.5,
        ..default()
    }
}
