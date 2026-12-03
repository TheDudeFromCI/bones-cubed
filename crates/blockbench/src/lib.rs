//! Load Blockbench project files into Bevy. Models keep their rig, texture
//! sources and clips so differently assembled instances can share one asset.

mod animation;
mod assembly;
mod expression;
mod format;
mod geometry;

use std::io;
use std::sync::Arc;

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext, ReadAssetBytesError};
use bevy::mesh::skinning::SkinnedMeshInverseBindposes;
use bevy::prelude::*;

pub use animation::{AnimationClip, AnimationLoop, BonePose};
pub use assembly::{BoneEdit, BoneEditMode, BuiltModel, Joint, TextureOverlay};
pub use geometry::{Face as StaticFace, Vertex as StaticVertex};

use format::Project;
use geometry::Bone;

/// The number of Blockbench units in one Bevy world unit.
pub const UNITS_PER_BLOCK: f32 = 16.0;

/// Reads the rest-pose geometry from a Blockbench project without loading
/// images or building a skinned mesh.
///
/// Positions are in world units relative to the model origin. UVs are
/// relative to each face's texture slot.
pub fn read_static_faces(bytes: &[u8]) -> Result<Vec<StaticFace>, BlockbenchError> {
    let project = serde_json::from_slice(bytes)?;
    let bones = geometry::load_bones(&project)?;
    let mut transforms = Vec::with_capacity(bones.len());
    let mut faces = Vec::new();
    for bone in bones {
        let local = bone.rest.to_matrix();
        let transform = bone.parent.map_or(local, |parent| transforms[parent] * local);
        transforms.push(transform);
        for mut face in bone.faces {
            for vertex in &mut face.vertices {
                vertex.position = transform.transform_point3(vertex.position);
                vertex.normal = transform
                    .transform_vector3(vertex.normal)
                    .normalize_or_zero();
                if !vertex.position.is_finite() || !vertex.uv.is_finite() {
                    return Err(invalid("static face has an invalid position or UV"));
                }
            }
            faces.push(face);
        }
    }
    Ok(faces)
}

/// Registers the `.bbmodel` loader. Use with Bevy's asset, image and mesh plugins.
pub struct BlockbenchPlugin;

impl Plugin for BlockbenchPlugin {
    fn build(&self, app: &mut App) {
        app.init_asset::<BlockbenchModel>()
            .init_asset_loader::<BlockbenchLoader>();
    }
}

/// A shared model, loaded with its textures, group hierarchy and named clips.
#[derive(Asset, Debug, TypePath)]
pub struct BlockbenchModel {
    name: String,
    bones: Vec<Bone>,
    textures: Vec<image::RgbaImage>,
    clips: Vec<AnimationClip>,
    joints: Arc<[Joint]>,
    #[dependency]
    mesh: Handle<Mesh>,
    #[dependency]
    atlas: Handle<Image>,
    #[dependency]
    inverse_bindposes: Handle<SkinnedMeshInverseBindposes>,
    has_geometry: bool,
}

impl BlockbenchModel {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Group names in hierarchy order. Use the UUID for an ambiguous name.
    pub fn groups(&self) -> impl Iterator<Item = (&str, &str)> {
        self.bones[1..]
            .iter()
            .map(|bone| (bone.name.as_str(), bone.id.as_str()))
    }

    pub fn clips(&self) -> &[AnimationClip] {
        &self.clips
    }

    pub fn clip(&self, name: &str) -> Option<&AnimationClip> {
        self.clips.iter().find(|clip| clip.name() == name)
    }

    pub fn joints(&self) -> &Arc<[Joint]> {
        &self.joints
    }

    pub fn mesh(&self) -> &Handle<Mesh> {
        &self.mesh
    }

    pub fn atlas(&self) -> &Handle<Image> {
        &self.atlas
    }

    pub fn inverse_bindposes(&self) -> &Handle<SkinnedMeshInverseBindposes> {
        &self.inverse_bindposes
    }

    pub fn has_geometry(&self) -> bool {
        self.has_geometry
    }
}

#[derive(Default, TypePath)]
struct BlockbenchLoader;

impl AssetLoader for BlockbenchLoader {
    type Asset = BlockbenchModel;
    type Settings = ();
    type Error = BlockbenchError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &(),
        context: &mut LoadContext<'_>,
    ) -> Result<BlockbenchModel, BlockbenchError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let project: Project = serde_json::from_slice(&bytes)?;
        let bones = geometry::load_bones(&project)?;
        let clips = animation::load_clips(project.animations, &bones)?;
        let mut textures = Vec::with_capacity(project.textures.len());
        for texture in project.textures {
            textures.push(texture.load(context).await?);
        }
        let built = assembly::build_base(&bones, &textures)?;

        Ok(BlockbenchModel {
            name: project.name,
            bones,
            textures,
            clips,
            joints: built.joints,
            mesh: context.add_labeled_asset("mesh", built.mesh),
            atlas: context.add_labeled_asset("atlas", built.atlas),
            inverse_bindposes: context
                .add_labeled_asset("inverse_bindposes", built.inverse_bindposes),
            has_geometry: built.has_geometry,
        })
    }

    fn extensions(&self) -> &[&str] {
        &["bbmodel"]
    }
}

#[derive(Debug, thiserror::Error)]
pub enum BlockbenchError {
    #[error("could not read Blockbench project: {0}")]
    Io(#[from] io::Error),
    #[error("invalid Blockbench project JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("could not read external texture: {0}")]
    ExternalTexture(#[from] ReadAssetBytesError),
    #[error("could not decode texture {name:?}: {message}")]
    Texture { name: String, message: String },
    #[error("{0}")]
    Invalid(String),
}

fn invalid(message: impl Into<String>) -> BlockbenchError {
    BlockbenchError::Invalid(message.into())
}
