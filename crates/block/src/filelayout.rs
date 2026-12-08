use std::collections::HashMap;

use bones_cubed_common::ContentId;
use serde::Deserialize;

#[cfg(feature = "render")]
use crate::models::face::TextureRotation;
use crate::rotation::BlockRotation;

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

    /// A custom block with user-defined geometry.
    Custom(CustomPropertiesLayout),
}

#[derive(Debug, Deserialize)]
#[cfg_attr(not(feature = "render"), allow(dead_code))]
pub struct CustomPropertiesLayout {
    pub model: ContentId,
    pub tileset: ContentId,
    pub tiles: Vec<String>,
}

#[derive(Debug, Deserialize)]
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

/// The layout of a block face's texture, which determines how the texture is
/// applied to the face.
#[derive(Debug, Default, Deserialize)]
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
}
