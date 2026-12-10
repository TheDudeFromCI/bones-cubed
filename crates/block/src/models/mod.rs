#[cfg(feature = "render")]
use bevy::asset::{UntypedAssetId, VisitAssetDependencies};
use bevy::math::IVec3;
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
use crate::shape::{ShapeKind, ShapeProperties};

#[cfg(feature = "render")]
pub mod cube;
pub mod culling;
#[cfg(feature = "render")]
pub mod custom;
#[cfg(feature = "render")]
pub mod face;
#[cfg(feature = "render")]
mod helper;
#[cfg(feature = "render")]
mod shape;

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

    /// A parametric shape, textured like a cube. Its size comes from the
    /// property bits of each block's state (see [`crate::shape`]).
    Shape(ShapeKind, #[cfg(feature = "render")] CubeProperties),

    /// Several blocks in one cell. A composite block's state is an index into
    /// its chunk's list of compositions, so the model itself has no
    /// geometry: the world meshes each part of the composition.
    Composite,
}

#[cfg(feature = "render")]
impl VisitAssetDependencies for BlockModel {
    fn visit_dependencies(&self, visit: &mut impl FnMut(UntypedAssetId)) {
        if let Some(tileset) = self.tileset() {
            tileset.visit_dependencies(visit);
        }
    }
}

impl BlockModel {
    /// Appends the geometry of this block shape to the given mesh, applying the
    /// given transform and culling. `state` supplies the properties of a
    /// [`Self::Shape`]; its orientation is applied by the caller through
    /// `transform`.
    #[cfg(feature = "render")]
    pub fn append_model(
        &self,
        state: u16,
        culling: Culling,
        transform: Transform,
        mesh: &mut TerrainMesh,
    ) {
        match self {
            BlockModel::Empty | BlockModel::Composite => {}
            BlockModel::Cube(properties) => cube::build(properties, culling, transform, mesh),
            BlockModel::Custom(properties) => properties.append(transform, mesh),
            BlockModel::Shape(kind, properties) => shape::build(
                properties,
                ShapeProperties::from_state(*kind, state),
                culling,
                transform,
                mesh,
            ),
        }
    }

    /// Returns true if this block shape has no geometry and should not be
    /// rendered. Composite blocks are not empty: their parts are.
    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        matches!(self, BlockModel::Empty)
    }

    /// Returns true for the model of composite blocks.
    #[inline(always)]
    pub fn is_composite(&self) -> bool {
        matches!(self, BlockModel::Composite)
    }

    /// The kind of shape, for [`Self::Shape`] models.
    pub fn shape_kind(&self) -> Option<ShapeKind> {
        match self {
            BlockModel::Shape(kind, ..) => Some(*kind),
            _ => None,
        }
    }

    /// Gets the tileset used by this block shape, if any.
    #[cfg(feature = "render")]
    pub fn tileset(&self) -> Option<&Handle<Tileset>> {
        match self {
            BlockModel::Empty | BlockModel::Composite => None,
            BlockModel::Cube(properties) | BlockModel::Shape(_, properties) => {
                Some(&properties.tileset)
            }
            BlockModel::Custom(properties) => Some(&properties.tileset),
        }
    }

    /// Gets how this model's face in a local direction (such as
    /// `IVec3::Y` for its top) occludes the adjacent block. `state` supplies
    /// the properties of a [`Self::Shape`].
    ///
    /// Composite blocks return [`FaceOcclusionShape::None`] here: their
    /// occlusion depends on their parts, which only their chunk knows.
    pub fn occludes(&self, state: u16, direction: IVec3) -> FaceOcclusionShape {
        match self {
            Self::Empty | Self::Custom(..) | Self::Composite => FaceOcclusionShape::None,
            Self::Cube(..) => FaceOcclusionShape::Full,
            Self::Shape(kind, ..) => {
                if ShapeProperties::from_state(*kind, state).covers_face(direction) {
                    FaceOcclusionShape::Full
                } else {
                    FaceOcclusionShape::None
                }
            }
        }
    }
}
