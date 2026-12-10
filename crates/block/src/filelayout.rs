use std::collections::HashMap;

use bones_cubed_common::ContentId;
use serde::Deserialize;

#[cfg(feature = "render")]
use crate::models::face::TextureRotation;
use crate::rotation::BlockRotation;
use crate::shape::ShapeKind;

#[derive(Debug, Default, Deserialize)]
#[serde(rename = "Block")]
pub struct BlockFileLayout {
    /// The name of the block type.
    pub name: String,

    /// The model of the block.
    pub model: BlockModelLayout,

    /// Overrides the default solidity of the model.
    pub solid: Option<bool>,

    /// The orientations allowed for instances of this block.
    #[serde(default)]
    pub allow_rotation: BlockRotation,

    /// Custom metadata for the block type.
    #[serde(default)]
    pub properties: HashMap<Box<str>, Box<str>>,
}

#[derive(Debug, Default, Deserialize)]
pub enum BlockModelLayout {
    /// An empty block with no geometry.
    #[default]
    Empty,

    /// A standard cube block.
    Cube(CubePropertiesLayout),

    /// A cube and a labeled sub-asset for each shape with the same textures.
    Generic(CubePropertiesLayout),

    /// A custom block with user-defined geometry.
    Custom(CustomPropertiesLayout),

    /// A slab, textured like a cube.
    Slab(CubePropertiesLayout),

    /// A ramp, textured like a cube.
    Ramp(CubePropertiesLayout),

    /// An edge bar, textured like a cube.
    Edge(CubePropertiesLayout),

    /// A corner cube, textured like a cube.
    Corner(CubePropertiesLayout),

    /// A staircase, textured like a cube.
    Stairs(CubePropertiesLayout),

    /// Several blocks in one cell, listed in the chunk.
    Composite,
}

impl BlockModelLayout {
    /// The shape of a shape model, with its cube textures.
    pub fn into_shape(self) -> Result<(ShapeKind, CubePropertiesLayout), Self> {
        match self {
            Self::Slab(cube) => Ok((ShapeKind::Slab, cube)),
            Self::Ramp(cube) => Ok((ShapeKind::Ramp, cube)),
            Self::Edge(cube) => Ok((ShapeKind::Edge, cube)),
            Self::Corner(cube) => Ok((ShapeKind::Corner, cube)),
            Self::Stairs(cube) => Ok((ShapeKind::Stairs, cube)),
            other => Err(other),
        }
    }
}

#[derive(Debug, Deserialize)]
#[cfg_attr(not(feature = "render"), allow(dead_code))]
pub struct CustomPropertiesLayout {
    pub model: ContentId,
    pub tileset: ContentId,
    pub tiles: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(try_from = "CubeFaceLayouts")]
#[cfg_attr(not(feature = "render"), allow(dead_code))]
pub struct CubePropertiesLayout {
    /// The content ID of the tileset used by this block.
    pub tileset: ContentId,

    /// The layout of the top face of the cube.
    pub top: BlockTextureLayout,

    /// The layout of the bottom face of the cube.
    pub bottom: BlockTextureLayout,

    /// The layout of the north face of the cube.
    pub north: BlockTextureLayout,

    /// The layout of the south face of the cube.
    pub south: BlockTextureLayout,

    /// The layout of the east face of the cube.
    pub east: BlockTextureLayout,

    /// The layout of the west face of the cube.
    pub west: BlockTextureLayout,
}

#[derive(Deserialize)]
struct CubeFaceLayouts {
    tileset: ContentId,
    all: Option<BlockTextureLayout>,
    top: Option<BlockTextureLayout>,
    bottom: Option<BlockTextureLayout>,
    north: Option<BlockTextureLayout>,
    south: Option<BlockTextureLayout>,
    east: Option<BlockTextureLayout>,
    west: Option<BlockTextureLayout>,
}

impl TryFrom<CubeFaceLayouts> for CubePropertiesLayout {
    type Error = String;

    fn try_from(layout: CubeFaceLayouts) -> Result<Self, Self::Error> {
        let face = |name, specific: Option<BlockTextureLayout>| {
            specific
                .or_else(|| layout.all.clone())
                .ok_or_else(|| format!("missing `{name}` face (specify `{name}` or `all`)"))
        };
        Ok(Self {
            tileset: layout.tileset,
            top: face("top", layout.top)?,
            bottom: face("bottom", layout.bottom)?,
            north: face("north", layout.north)?,
            south: face("south", layout.south)?,
            east: face("east", layout.east)?,
            west: face("west", layout.west)?,
        })
    }
}

/// The layout of a block face's texture, which determines how the texture is
/// applied to the face.
#[derive(Debug, Default, Clone, Deserialize)]
#[cfg_attr(not(feature = "render"), allow(dead_code))]
pub struct BlockTextureLayout {
    /// The name of the tile to use for this block face.
    pub tile: String,

    /// The rotation to apply to the texture on this face.
    #[serde(default)]
    pub rotation: TextureRotationLayout,

    /// Whether to mirror the texture on this face across the X axis.
    #[serde(default)]
    pub mirror_x: bool,

    /// Whether to mirror the texture on this face across the Y axis.
    #[serde(default)]
    pub mirror_y: bool,
}

#[cfg(feature = "render")]
impl BlockTextureLayout {
    /// Computes the final texture rotation for this block face, taking into
    /// account the specified rotation and mirroring.
    pub fn tex_rotation(&self) -> TextureRotation {
        let mut rotation = TextureRotation::identity();

        if self.mirror_x {
            rotation.mirror_x();
        }

        if self.mirror_y {
            rotation.mirror_y();
        }

        match self.rotation {
            TextureRotationLayout::Rotate0 => {}
            TextureRotationLayout::Rotate90 => rotation.rotate(90.0),
            TextureRotationLayout::Rotate180 => rotation.rotate(180.0),
            TextureRotationLayout::Rotate270 => rotation.rotate(270.0),
        }
        rotation
    }
}

/// The rotation to apply to a block face's texture.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
pub enum TextureRotationLayout {
    /// No rotation.
    #[default]
    #[serde(rename = "0")]
    Rotate0,

    /// Rotate the texture 90 degrees clockwise.
    #[serde(rename = "90")]
    Rotate90,

    /// Rotate the texture 180 degrees clockwise.
    #[serde(rename = "180")]
    Rotate180,

    /// Rotate the texture 270 degrees clockwise.
    #[serde(rename = "270")]
    Rotate270,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_file_parses_rotation_modes() {
        for (field, expected) in [
            ("", BlockRotation::Fixed),
            ("allow_rotation: false,", BlockRotation::Fixed),
            ("allow_rotation: axis,", BlockRotation::Axis),
            ("allow_rotation: y,", BlockRotation::Y),
            ("allow_rotation: full,", BlockRotation::Full),
        ] {
            let layout: BlockFileLayout =
                ron::from_str(&format!(r#"Block(name: "Test", model: Empty, {field})"#)).unwrap();
            assert_eq!(layout.allow_rotation, expected);
        }
        assert!(
            ron::from_str::<BlockFileLayout>(
                r#"Block(name: "Test", model: Empty, allow_rotation: true)"#
            )
            .is_err()
        );
    }

    #[test]
    fn block_file_parses_shapes() {
        let face = |name: &str| format!("{name}: (tile: \"t\")");
        let faces = ["top", "bottom", "north", "south", "east", "west"]
            .map(face)
            .join(", ");
        for (model, kind) in [
            ("Slab", ShapeKind::Slab),
            ("Ramp", ShapeKind::Ramp),
            ("Edge", ShapeKind::Edge),
            ("Corner", ShapeKind::Corner),
            ("Stairs", ShapeKind::Stairs),
        ] {
            let layout: BlockFileLayout = ron::Options::default()
                .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
                .from_str(&format!(
                    r#"Block(name: "Test", model: {model}((tileset: "<tileset:a:b>", {faces})))"#
                ))
                .unwrap();
            assert_eq!(layout.model.into_shape().unwrap().0, kind);
        }
        let layout: BlockFileLayout =
            ron::from_str(r#"Block(name: "Test", model: Composite)"#).unwrap();
        assert!(matches!(layout.model, BlockModelLayout::Composite));
    }

    #[test]
    fn a_missing_face_without_a_default_is_a_parse_error() {
        let result = ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
            .from_str::<BlockFileLayout>(
                r#"Block(name: "Missing faces", model: Generic((tileset: "<tileset:a:b>", top: (tile: "t"))))"#,
            );
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("missing `bottom` face")
        );
    }
}
