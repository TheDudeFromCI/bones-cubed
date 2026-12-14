//! Load Blockbench project files into Bevy. Models keep their rig, texture
//! sources and clips so differently assembled instances can share one asset.

#[cfg(feature = "render")]
mod animation;
#[cfg(feature = "render")]
mod assembly;
#[cfg(feature = "render")]
mod expression;
#[cfg(feature = "render")]
mod format;
#[cfg(feature = "render")]
mod geometry;

use std::io;
#[cfg(feature = "render")]
use std::sync::Arc;

#[cfg(feature = "render")]
pub use animation::{AnimationClip, AnimationLoop, BonePose};
#[cfg(feature = "render")]
pub use assembly::{BoneEdit, BoneEditMode, BuiltModel, Joint, TextureOverlay};
#[cfg(feature = "render")]
use bevy::asset::ReadAssetBytesError;
use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext};
#[cfg(feature = "render")]
use bevy::mesh::skinning::SkinnedMeshInverseBindposes;
use bevy::prelude::*;
#[cfg(feature = "render")]
use format::Project;
#[cfg(feature = "render")]
use geometry::Bone;
#[cfg(feature = "render")]
pub use geometry::{Face as StaticFace, Vertex as StaticVertex};

/// The number of Blockbench units in one Bevy world unit.
pub const UNITS_PER_BLOCK: f32 = 16.0;

/// Reads the rest-pose geometry from a Blockbench project without loading
/// images or building a skinned mesh.
///
/// Positions are in world units relative to the model origin. UVs are
/// relative to each face's texture slot.
#[cfg(feature = "render")]
pub fn read_static_faces(bytes: &[u8]) -> Result<Vec<StaticFace>, BlockbenchError> {
    let project = serde_json::from_slice(bytes)?;
    let bones = geometry::load_bones(&project)?;
    let mut transforms = Vec::with_capacity(bones.len());
    let mut faces = Vec::new();
    for bone in bones {
        let local = bone.rest.to_matrix();
        let transform = bone
            .parent
            .map_or(local, |parent| transforms[parent] * local);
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

/// Registers the `.bbmodel` loader. Rendering also needs Bevy image and mesh
/// plugins.
pub struct BlockbenchPlugin;

impl Plugin for BlockbenchPlugin {
    fn build(&self, app: &mut App) {
        app.init_asset::<BlockbenchModel>()
            .init_asset_loader::<BlockbenchLoader>();
    }
}

/// A shared Blockbench model. Rendering loads its textures, rig and named
/// clips.
#[derive(Asset, Debug, TypePath)]
pub struct BlockbenchModel {
    name: String,
    #[cfg(feature = "render")]
    bones: Vec<Bone>,
    #[cfg(feature = "render")]
    textures: Vec<image::RgbaImage>,
    #[cfg(feature = "render")]
    clips: Vec<AnimationClip>,
    #[cfg(feature = "render")]
    joints: Arc<[Joint]>,
    #[cfg(feature = "render")]
    #[dependency]
    mesh: Handle<Mesh>,
    #[cfg(feature = "render")]
    #[dependency]
    atlas: Handle<Image>,
    #[cfg(feature = "render")]
    #[dependency]
    inverse_bindposes: Handle<SkinnedMeshInverseBindposes>,
    #[cfg(feature = "render")]
    has_geometry: bool,
    #[cfg(feature = "render")]
    rest_bounds: Option<(Vec3, Vec3)>,
}

impl BlockbenchModel {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Group names in hierarchy order. Use the UUID for an ambiguous name.
    #[cfg(feature = "render")]
    pub fn groups(&self) -> impl Iterator<Item = (&str, &str)> {
        self.bones[1 ..]
            .iter()
            .map(|bone| (bone.name.as_str(), bone.id.as_str()))
    }

    #[cfg(feature = "render")]
    pub fn clips(&self) -> &[AnimationClip] {
        &self.clips
    }

    #[cfg(feature = "render")]
    pub fn clip(&self, name: &str) -> Option<&AnimationClip> {
        self.clips.iter().find(|clip| clip.name() == name)
    }

    #[cfg(feature = "render")]
    pub fn joints(&self) -> &Arc<[Joint]> {
        &self.joints
    }

    #[cfg(feature = "render")]
    pub fn mesh(&self) -> &Handle<Mesh> {
        &self.mesh
    }

    #[cfg(feature = "render")]
    pub fn atlas(&self) -> &Handle<Image> {
        &self.atlas
    }

    #[cfg(feature = "render")]
    pub fn inverse_bindposes(&self) -> &Handle<SkinnedMeshInverseBindposes> {
        &self.inverse_bindposes
    }

    #[cfg(feature = "render")]
    pub fn has_geometry(&self) -> bool {
        self.has_geometry
    }

    /// The smallest axis-aligned box around the base mesh in its rest pose,
    /// as `(min, max)` in model space, in blocks. `None` when the model has
    /// no geometry. Animations and appearance edits are not included.
    #[cfg(feature = "render")]
    pub fn rest_bounds(&self) -> Option<(Vec3, Vec3)> {
        self.rest_bounds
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
        _context: &mut LoadContext<'_>,
    ) -> Result<BlockbenchModel, BlockbenchError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        #[cfg(feature = "render")]
        {
            let project: Project = serde_json::from_slice(&bytes)?;
            let bones = geometry::load_bones(&project)?;
            let clips = animation::load_clips(project.animations, &bones)?;
            let mut textures = Vec::with_capacity(project.textures.len());
            for texture in project.textures {
                textures.push(texture.load(_context).await?);
            }
            let built = assembly::build_base(&bones, &textures)?;
            let rest_bounds = mesh_bounds(&built.mesh);

            Ok(BlockbenchModel {
                name: project.name,
                bones,
                textures,
                clips,
                joints: built.joints,
                mesh: _context.add_labeled_asset("mesh", built.mesh),
                atlas: _context.add_labeled_asset("atlas", built.atlas),
                inverse_bindposes: _context
                    .add_labeled_asset("inverse_bindposes", built.inverse_bindposes),
                has_geometry: built.has_geometry,
                rest_bounds,
            })
        }
        #[cfg(not(feature = "render"))]
        {
            #[derive(serde::Deserialize)]
            struct Metadata {
                #[serde(default)]
                name: String,
            }
            let Metadata { name } = serde_json::from_slice(&bytes)?;
            Ok(BlockbenchModel { name })
        }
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
    #[cfg(feature = "render")]
    #[error("could not read external texture: {0}")]
    ExternalTexture(#[from] ReadAssetBytesError),
    #[cfg(feature = "render")]
    #[error("could not decode texture {name:?}: {message}")]
    Texture { name: String, message: String },
    #[cfg(feature = "render")]
    #[error("{0}")]
    Invalid(String),
}

/// The axis-aligned bounds of a mesh's positions, if it has any.
#[cfg(feature = "render")]
fn mesh_bounds(mesh: &Mesh) -> Option<(Vec3, Vec3)> {
    let positions = mesh.attribute(Mesh::ATTRIBUTE_POSITION)?.as_float3()?;
    positions.iter().fold(None, |bounds, &position| {
        let position = Vec3::from_array(position);
        Some(match bounds {
            Some((min, max)) => (position.min(min), position.max(max)),
            None => (position, position),
        })
    })
}

#[cfg(feature = "render")]
fn invalid(message: impl Into<String>) -> BlockbenchError {
    BlockbenchError::Invalid(message.into())
}
