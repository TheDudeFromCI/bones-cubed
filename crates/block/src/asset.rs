use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext};
#[cfg(feature = "render")]
use bevy::asset::{LoadDirectError, ReadAssetBytesError};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
#[cfg(feature = "render")]
use bones_cubed_blockbench::BlockbenchError;
use bones_cubed_common::ContentIdError;
#[cfg(not(feature = "render"))]
use bones_cubed_common::ContentKind;
use ron::extensions::Extensions;

use crate::filelayout::{BlockFileLayout, BlockModelLayout};
#[cfg(feature = "render")]
use crate::models;
use crate::models::BlockModel;

/// An asset that defines the properties of a block type.
#[derive(Debug, Clone, Asset, TypePath)]
#[type_path = "bones_cubed::block::asset"]
pub struct Block {
    /// The name of this block type.
    name: Box<str>,

    /// The model for this block type, which determines how it is rendered and
    /// culled.
    model: BlockModel,

    solid: bool,
    properties: HashMap<Box<str>, Box<str>>,
}

impl Block {
    /// Creates a block with model-based solidity and an empty property map.
    pub fn new(name: impl Into<Box<str>>, model: BlockModel) -> Self {
        Self {
            name: name.into(),
            solid: !model.is_empty(),
            model,
            properties: HashMap::default(),
        }
    }

    /// Gets the display name of this block asset.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Gets the model of this block asset.
    pub fn model(&self) -> &BlockModel {
        &self.model
    }

    /// Returns whether this block is marked solid.
    pub fn is_solid(&self) -> bool {
        self.solid
    }

    /// Returns the custom string properties of this block asset.
    pub fn properties(&self) -> &HashMap<Box<str>, Box<str>> {
        &self.properties
    }

    /// Returns the value of a custom property, if present.
    pub fn get_property(&self, key: &str) -> Option<&str> {
        self.properties.get(key).map(|value| value.as_ref())
    }
}

/// A loader for Block asset files.
#[derive(Debug, Default, TypePath)]
#[type_path = "bones_cubed::block::asset"]
pub struct BlockAssetLoader;
impl AssetLoader for BlockAssetLoader {
    type Asset = Block;
    type Settings = ();
    type Error = BlockLoaderError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &Self::Settings,
        ctx: &mut LoadContext<'_>,
    ) -> Result<Self::Asset, Self::Error> {
        let mut bytes = vec![];
        reader.read_to_end(&mut bytes).await?;

        let layout: BlockFileLayout = ron::Options::default()
            .with_default_extension(Extensions::UNWRAP_NEWTYPES)
            .with_default_extension(Extensions::IMPLICIT_SOME)
            .with_default_extension(Extensions::UNWRAP_VARIANT_NEWTYPES)
            .from_bytes(&bytes)?;

        let shape = match layout.model {
            BlockModelLayout::Empty => BlockModel::Empty,
            #[cfg(feature = "render")]
            BlockModelLayout::Cube(properties) => models::cube::load(properties, ctx).await?,
            #[cfg(feature = "render")]
            BlockModelLayout::Custom(properties) => models::custom::load(properties, ctx).await?,
            #[cfg(not(feature = "render"))]
            BlockModelLayout::Cube(properties) => {
                properties.tileset.resolve(ctx, ContentKind::Tileset)?;
                BlockModel::Cube()
            }
            #[cfg(not(feature = "render"))]
            BlockModelLayout::Custom(properties) => {
                properties.tileset.resolve(ctx, ContentKind::Tileset)?;
                properties.model.resolve(ctx, ContentKind::Model)?;
                BlockModel::Custom()
            }
        };

        info!("Loaded block asset '{}' from {:?}", layout.name, ctx.path());

        let mut block = Block::new(layout.name, shape);
        block.solid = layout.solid.unwrap_or(block.solid);
        block.properties = layout.properties.into_iter().collect();
        Ok(block)
    }

    fn extensions(&self) -> &[&str] {
        &["block"]
    }
}

/// Errors that can occur during block asset loading.
#[derive(Debug, thiserror::Error)]
pub enum BlockLoaderError {
    /// An error occurred while reading the block file.
    #[error("Failed to read block file: {0}")]
    Io(#[from] std::io::Error),

    /// An error occurred while parsing the block file.
    #[error("Failed to parse block file: {0}")]
    ParsingError(#[from] ron::de::SpannedError),

    /// Errors from the tileset loader.
    #[cfg(feature = "render")]
    #[error("Tileset loading error: {0}")]
    TilesetLoaderError(#[from] LoadDirectError),

    /// An error occurred while reading the Blockbench project.
    #[cfg(feature = "render")]
    #[error("Failed to read custom block model: {0}")]
    ReadCustomModel(#[from] ReadAssetBytesError),

    /// The Blockbench project could not be parsed into static geometry.
    #[cfg(feature = "render")]
    #[error("Failed to parse custom block model: {0}")]
    InvalidCustomModel(#[from] BlockbenchError),

    /// A face uses a texture slot without a corresponding tile name.
    #[cfg(feature = "render")]
    #[error("No tileset tile mapped to Blockbench texture slot {0}")]
    UnmappedTexture(usize),

    /// A face is explicitly untextured and has no tile to sample.
    #[cfg(feature = "render")]
    #[error("Custom block faces must reference a Blockbench texture slot")]
    UntexturedFace,

    /// A tile specified in the block file was not found in the tileset.
    #[cfg(feature = "render")]
    #[error("Tile '{tile}' not found in tileset '{tileset}'")]
    UnknownTile {
        /// The name of the tile that was not found.
        tile: String,

        /// The name of the tileset that was searched.
        tileset: String,
    },

    /// An error occurred while resolving a content ID from the block file.
    #[error("Content reference error: {0}")]
    PathError(#[from] ContentIdError),
}
