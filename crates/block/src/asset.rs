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
#[cfg(feature = "render")]
use bones_cubed_common::mesh::TerrainMesh;
use ron::extensions::Extensions;

use crate::filelayout::{BlockFileLayout, BlockModelLayout};
#[cfg(feature = "render")]
use crate::models;
use crate::models::BlockModel;
#[cfg(feature = "render")]
use crate::models::culling::Culling;
use crate::models::culling::FaceOcclusionShape;
use crate::rotation::{BlockRotation, MIRRORED, RotationAxis, is_mirrored};
use crate::shape::{ShapeKind, ShapeProperties, rotation_bits, with_rotation_bits};

/// An asset that defines the properties of a block type.
#[derive(Debug, Clone, Asset, TypePath)]
#[type_path = "bones_cubed::block::asset"]
pub struct Block {
    /// The name of this block type.
    name: Box<str>,

    /// The model for this block type, which determines how it is rendered and
    /// culled.
    model: BlockModel,

    rotation: BlockRotation,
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
            rotation: BlockRotation::default(),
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

    /// Sets the orientations available to instances of this block.
    pub fn with_rotation(mut self, rotation: BlockRotation) -> Self {
        self.rotation = rotation;
        self
    }

    /// Gets the rotation mode for this block asset.
    pub fn rotation(&self) -> BlockRotation {
        self.rotation
    }

    /// Returns the next orientation state, wrapping back to the default (0).
    /// Fixed blocks return the input state.
    pub fn rotate(&self, state: u16) -> u16 {
        self.rotation.next(state)
    }

    /// Turns the block 90 degrees around an axis of its chunk, within its
    /// rotation mode. Axis-aligned blocks keep the axis of their local Y
    /// direction.
    pub fn rotate_around(&self, state: u16, axis: RotationAxis) -> u16 {
        self.rotation.around(state, axis)
    }

    /// Reflects the block across the chunk plane that `normal` is
    /// perpendicular to: [`RotationAxis::X`] swaps east and west. The mirror
    /// image keeps the shape properties of `state`, and its geometry and
    /// textures are reflected. Returns `state` unchanged if the rotation mode
    /// has no orientation for the mirror image: fixed blocks never mirror,
    /// and blocks that turn only around Y or align with an axis may not be
    /// mirrored every way.
    pub fn mirror(&self, state: u16, normal: RotationAxis) -> u16 {
        self.rotation.mirror(state, normal)
    }

    /// The chunk directions of this block's local X, Y and Z axes (right,
    /// up and front) for a state. Fixed blocks always use the chunk axes.
    /// In a mirrored state, right is reversed.
    pub fn basis(&self, state: u16) -> [IVec3; 3] {
        self.rotation.basis(state)
    }

    /// The first orientation of this block's rotation mode whose local up
    /// points along `up`, keeping the shape properties and the mirror flag
    /// of `state`. Returns `state` unchanged if no orientation points that
    /// way.
    pub fn facing(&self, state: u16, up: IVec3) -> u16 {
        let mirrored = with_rotation_bits(state, state & MIRRORED);
        let mut candidate = mirrored;
        for _ in 0 .. 24 {
            if self.basis(candidate)[1] == up {
                return candidate;
            }
            candidate = self.rotate(candidate);
            if candidate == mirrored {
                break;
            }
        }
        state
    }

    /// The kind of shape this block has, if its model is a shape.
    pub fn shape_kind(&self) -> Option<ShapeKind> {
        self.model.shape_kind()
    }

    /// The shape properties stored in a state, if this block is a shape.
    pub fn shape(&self, state: u16) -> Option<ShapeProperties> {
        self.shape_kind()
            .map(|kind| ShapeProperties::from_state(kind, state))
    }

    /// Whether this is a composite block, whose state indexes its chunk's
    /// list of compositions.
    pub fn is_composite(&self) -> bool {
        self.model.is_composite()
    }

    /// How this block's face pointing along `direction`, in chunk axes,
    /// occludes the adjacent block.
    pub fn occludes(&self, state: u16, direction: IVec3) -> FaceOcclusionShape {
        let [right, up, front] = self.basis(state);
        let local = IVec3::new(
            right.dot(direction),
            up.dot(direction),
            front.dot(direction),
        );
        self.model.occludes(state, local)
    }

    /// Appends a block instance's mesh at the cell's minimum corner,
    /// rotating around its center. Culling flags use chunk axes.
    #[cfg(feature = "render")]
    pub fn append_mesh(
        &self,
        state: u16,
        mut culling: Culling,
        origin: Vec3,
        mesh: &mut TerrainMesh,
    ) {
        let mut transform = Transform::from_translation(origin);
        if rotation_bits(state) != 0
            && self.rotation != BlockRotation::Fixed
            && !self.model.is_empty()
        {
            let [right, up, front] = self.rotation.basis(state);
            // A mirrored orientation is a reflection across local X, then a
            // rotation: a scale of -1 along X, which the mesh code sees as
            // turning its triangles inside out and corrects.
            let mirrored = is_mirrored(state);
            let turned_right = if mirrored { -right } else { right };
            let orientation = Quat::from_mat3(&Mat3::from_cols(
                turned_right.as_vec3(),
                up.as_vec3(),
                front.as_vec3(),
            ));
            transform.rotation = orientation;
            if mirrored {
                transform.scale = Vec3::new(-1.0, 1.0, 1.0);
            }
            // Turn around the cell's center rather than its corner.
            let center = Vec3::splat(0.5);
            let turned_center = orientation * (transform.scale * center);
            transform.translation = origin + center - turned_center;
            culling = culling.to_local(right, up, front);
        }
        self.model.append_model(state, culling, transform, mesh);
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

        let shape = match layout.model.into_shape() {
            #[cfg(feature = "render")]
            Ok((kind, properties)) => match models::cube::load(properties, ctx).await? {
                BlockModel::Cube(properties) => BlockModel::Shape(kind, properties),
                _ => unreachable!("cube::load returns a cube model"),
            },
            #[cfg(not(feature = "render"))]
            Ok((kind, properties)) => {
                properties.tileset.resolve(ctx, ContentKind::Tileset)?;
                BlockModel::Shape(kind)
            }
            Err(BlockModelLayout::Composite) => BlockModel::Composite,
            Err(model) => match model {
                BlockModelLayout::Empty => BlockModel::Empty,
                #[cfg(feature = "render")]
                BlockModelLayout::Cube(properties) => models::cube::load(properties, ctx).await?,
                #[cfg(feature = "render")]
                BlockModelLayout::Custom(properties) => {
                    models::custom::load(properties, ctx).await?
                }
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
                _ => unreachable!("shapes and composites are handled above"),
            },
        };

        info!("Loaded block asset '{}' from {:?}", layout.name, ctx.path());

        let mut block = Block::new(layout.name, shape).with_rotation(layout.allow_rotation);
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
