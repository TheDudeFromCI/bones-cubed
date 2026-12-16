use std::fmt;

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bones_cubed_blockbench::BlockbenchModel;
use bones_cubed_common::{ContentIdError, ContentKind};
use ron::extensions::Extensions;

use crate::filelayout::ActorFileLayout;

/// The default name for an actor asset that has no display name.
pub const DEFAULT_ACTOR_NAME: &str = "<Unnamed Actor Asset>";

/// An actor definition and its shared, animated Blockbench model.
#[derive(Debug, Asset, TypePath)]
#[type_path = "bones_cubed::actor::asset"]
pub struct Actor {
    #[dependency]
    model: Handle<BlockbenchModel>,
    properties: HashMap<Box<str>, Box<str>>,
    fixed: bool,
    size: UVec3,
    face_shading: f32,
}

impl Actor {
    pub const NAME_PROPERTY: &'static str = "name";
    /// The model content ID from the actor definition.
    pub const MODEL_PROPERTY: &'static str = "model";
    pub const DEFAULT_ANIMATION_PROPERTY: &'static str = "default_animation";
    pub const FIXED_PROPERTY: &'static str = "fixed";
    pub const VARIETY_PROPERTY: &'static str = "variety";
    pub const SIZE_PROPERTY: &'static str = "size";
    pub const FACE_SHADING_PROPERTY: &'static str = "face_shading";

    /// The face shading strength used when the actor is rendered with the
    /// default tileset material. Defaults to 1.0, the same as a `.tiles` file.
    pub fn face_shading(&self) -> f32 {
        self.face_shading
    }

    /// Whether asset-driven placement anchors this actor to the voxel grid.
    pub fn is_fixed(&self) -> bool {
        self.fixed
    }

    /// The actor's dimensions in world voxels along X, Y and Z.
    pub fn size(&self) -> UVec3 {
        self.size
    }

    /// The shared Blockbench model, including its rig and named animations.
    pub fn model(&self) -> &Handle<BlockbenchModel> {
        &self.model
    }

    /// The custom properties and explicitly provided built-in fields as
    /// strings.
    pub fn properties(&self) -> &HashMap<Box<str>, Box<str>> {
        &self.properties
    }

    pub fn get_property(&self, key: &str) -> Option<&str> {
        self.properties.get(key).map(|value| value.as_ref())
    }

    pub fn name(&self) -> &str {
        self.get_property(Self::NAME_PROPERTY)
            .unwrap_or(DEFAULT_ACTOR_NAME)
    }

    /// The game-defined variety named by this actor definition.
    pub fn variety(&self) -> Option<&str> {
        self.get_property(Self::VARIETY_PROPERTY)
    }

    pub fn model_path(&self) -> Option<&str> {
        self.get_property(Self::MODEL_PROPERTY)
    }

    pub fn get_default_animation(&self) -> Option<&str> {
        self.get_property(Self::DEFAULT_ANIMATION_PROPERTY)
    }
}

impl fmt::Display for Actor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.name().fmt(f)
    }
}

#[derive(Debug, Default, TypePath)]
#[type_path = "bones_cubed::actor::asset"]
pub struct ActorAssetLoader;

impl AssetLoader for ActorAssetLoader {
    type Asset = Actor;
    type Settings = ();
    type Error = ActorAssetLoaderError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &Self::Settings,
        ctx: &mut LoadContext<'_>,
    ) -> Result<Self::Asset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let layout: ActorFileLayout = ron::Options::default()
            .with_default_extension(Extensions::IMPLICIT_SOME)
            .from_bytes(&bytes)?;

        let path = layout.model.resolve(ctx, ContentKind::Model)?;
        let size = match layout.size.as_deref() {
            None => UVec3::ONE,
            Some(&[x, y, z]) if x > 0 && y > 0 && z > 0 => UVec3::new(x, y, z),
            Some(_) => return Err(ActorAssetLoaderError::InvalidSize),
        };
        let face_shading = layout.face_shading.unwrap_or(1.0);
        if !face_shading.is_finite() || face_shading < 0.0 {
            return Err(ActorAssetLoaderError::InvalidFaceShading(face_shading));
        }

        let mut properties: HashMap<_, _> = layout.properties.into_iter().collect();
        for (key, value) in [
            (
                Actor::MODEL_PROPERTY,
                Some(layout.model.to_string().into_boxed_str()),
            ),
            (Actor::NAME_PROPERTY, layout.name),
            (Actor::DEFAULT_ANIMATION_PROPERTY, layout.default_animation),
            (Actor::VARIETY_PROPERTY, layout.variety),
            (
                Actor::FIXED_PROPERTY,
                layout.fixed.map(|fixed| fixed.to_string().into_boxed_str()),
            ),
            (
                Actor::SIZE_PROPERTY,
                layout.size.map(|size| format!("{size:?}").into_boxed_str()),
            ),
            (
                Actor::FACE_SHADING_PROPERTY,
                layout
                    .face_shading
                    .map(|strength| strength.to_string().into_boxed_str()),
            ),
        ] {
            if properties.contains_key(key) {
                return Err(ActorAssetLoaderError::ReservedProperty(key));
            }
            if let Some(value) = value {
                properties.insert(key.into(), value);
            }
        }

        Ok(Actor {
            model: ctx.load(path),
            properties,
            fixed: layout.fixed.unwrap_or(false),
            size,
            face_shading,
        })
    }

    fn extensions(&self) -> &[&str] {
        &["actor"]
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ActorAssetLoaderError {
    #[error("failed to read actor file: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid actor file: {0}")]
    ParserError(#[from] ron::de::SpannedError),
    #[error("invalid actor model path: {0}")]
    ModelPath(#[from] ContentIdError),
    #[error("actor field {0:?} must be set on the actor definition, outside 'properties'")]
    ReservedProperty(&'static str),
    #[error("actor size must contain three positive voxel dimensions")]
    InvalidSize,
    #[error("actor face shading must be finite and not negative, but is {0}")]
    InvalidFaceShading(f32),
}
