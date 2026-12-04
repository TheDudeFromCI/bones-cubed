#[cfg(feature = "render")]
use bevy::prelude::*;
#[cfg(feature = "render")]
use bones_cubed_common::mesh::TerrainMesh;
#[cfg(feature = "render")]
use bones_cubed_tileset::material::Tileset;

#[cfg(feature = "render")]
use crate::models::cube::CubeProperties;
#[cfg(feature = "render")]
use crate::models::culling::Culling;
use crate::models::culling::FaceOcclusionShape;
#[cfg(feature = "render")]
use crate::models::custom::CustomProperties;

#[cfg(feature = "render")]
pub mod cube;
pub mod culling;
#[cfg(feature = "render")]
pub mod custom;
#[cfg(feature = "render")]
pub mod face;
#[cfg(feature = "render")]
mod helper;

/// Defines the shape of a block, which can be used for rendering and mesh
/// generation.
#[derive(Debug, Default, Clone)]
pub enum BlockModel {
    /// An empty block with no geometry.
    #[default]
    Empty,

    /// A standard cube block.
    Cube(#[cfg(feature = "render")] CubeProperties),

    /// A custom block with user-defined geometry.
    ///
    /// Custom blocks leave adjacent faces intact.
    Custom(#[cfg(feature = "render")] CustomProperties),
}

impl BlockModel {
    /// Appends the geometry of this block shape to the given mesh, applying the
    /// given transform and culling.
    #[cfg(feature = "render")]
    pub fn append_model(&self, culling: Culling, transform: Transform, mesh: &mut TerrainMesh) {
        match self {
            BlockModel::Empty => {}
            BlockModel::Cube(properties) => cube::build(properties, culling, transform, mesh),
            BlockModel::Custom(properties) => properties.append(transform, mesh),
        }
    }

    /// Returns true if this block shape has no geometry and should not be
    /// rendered.
    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        matches!(self, BlockModel::Empty)
    }

    /// Gets the tileset used by this block shape, if any.
    #[cfg(feature = "render")]
    pub fn tileset(&self) -> Option<&Handle<Tileset>> {
        match self {
            BlockModel::Empty => None,
            BlockModel::Cube(properties) => Some(&properties.tileset),
            BlockModel::Custom(properties) => Some(&properties.tileset),
        }
    }

    /// Gets how this block model occludes the adjacent block above it.
    #[inline(always)]
    pub fn occludes_up(&self) -> FaceOcclusionShape {
        match self {
            Self::Empty => FaceOcclusionShape::None,
            Self::Cube(..) => FaceOcclusionShape::Full,
            Self::Custom(..) => FaceOcclusionShape::None,
        }
    }

    /// Gets how this block model occludes the adjacent block below it.
    #[inline(always)]
    pub fn occludes_down(&self) -> FaceOcclusionShape {
        match self {
            Self::Empty => FaceOcclusionShape::None,
            Self::Cube(..) => FaceOcclusionShape::Full,
            Self::Custom(..) => FaceOcclusionShape::None,
        }
    }

    /// Gets how this block model occludes the adjacent block to the north of
    /// it.
    #[inline(always)]
    pub fn occludes_north(&self) -> FaceOcclusionShape {
        match self {
            Self::Empty => FaceOcclusionShape::None,
            Self::Cube(..) => FaceOcclusionShape::Full,
            Self::Custom(..) => FaceOcclusionShape::None,
        }
    }

    /// Gets how this block model occludes the adjacent block to the south of
    /// it.
    #[inline(always)]
    pub fn occludes_south(&self) -> FaceOcclusionShape {
        match self {
            Self::Empty => FaceOcclusionShape::None,
            Self::Cube(..) => FaceOcclusionShape::Full,
            Self::Custom(..) => FaceOcclusionShape::None,
        }
    }

    /// Gets how this block model occludes the adjacent block to the east of it.
    #[inline(always)]
    pub fn occludes_east(&self) -> FaceOcclusionShape {
        match self {
            Self::Empty => FaceOcclusionShape::None,
            Self::Cube(..) => FaceOcclusionShape::Full,
            Self::Custom(..) => FaceOcclusionShape::None,
        }
    }

    /// Gets how this block model occludes the adjacent block to the west of it.
    #[inline(always)]
    pub fn occludes_west(&self) -> FaceOcclusionShape {
        match self {
            Self::Empty => FaceOcclusionShape::None,
            Self::Cube(..) => FaceOcclusionShape::Full,
            Self::Custom(..) => FaceOcclusionShape::None,
        }
    }
}
