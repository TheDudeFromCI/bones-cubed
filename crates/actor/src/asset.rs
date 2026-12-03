use std::fmt;

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bones_cubed_blockbench::BlockbenchModel;
use bones_cubed_common::asset::{
    ContextRelativePathEtx, PropertyParserError, RelativePathError, parse_properties,
};

/// The default name for an actor asset that has no display name.
pub const DEFAULT_ACTOR_NAME: &str = "<Unnamed Actor Asset>";

/// An actor definition and its shared, animated Blockbench model.
#[derive(Debug, Asset, TypePath)]
#[type_path = "bones_cubed::actor::asset"]
pub struct Actor {
    #[dependency]
    model: Handle<BlockbenchModel>,
    properties: HashMap<Box<str>, Box<str>>,
}

impl Actor {
    pub const NAME_PROPERTY: &'static str = "name";
    /// The path to a `.bbmodel`, relative to the actor definition.
    pub const MODEL_PROPERTY: &'static str = "model";
    pub const DEFAULT_ANIMATION_PROPERTY: &'static str = "default_animation";

    /// The shared Blockbench model, including its rig and named animations.
    pub fn model(&self) -> &Handle<BlockbenchModel> {
        &self.model
    }

    /// The custom properties from the `.actor` file.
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
        let properties = parse_properties(reader).await?;
        let relative =
            properties
                .get(Actor::MODEL_PROPERTY)
                .ok_or(ActorAssetLoaderError::MissingProperty(
                    Actor::MODEL_PROPERTY,
                ))?;
        let path = ctx.get_relative_path(relative)?;
        if path.path().extension() != Some("bbmodel".as_ref()) {
            return Err(ActorAssetLoaderError::InvalidModel(relative.to_string()));
        }
        Ok(Actor {
            model: ctx.load(path),
            properties,
        })
    }

    fn extensions(&self) -> &[&str] {
        &["actor"]
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ActorAssetLoaderError {
    #[error("invalid actor file: {0}")]
    ParserError(#[from] PropertyParserError),
    #[error("required property missing from actor file: {0}")]
    MissingProperty(&'static str),
    #[error("invalid actor model path: {0}")]
    ModelPath(#[from] RelativePathError),
    #[error("actor model must be a .bbmodel file: {0}")]
    InvalidModel(String),
}
