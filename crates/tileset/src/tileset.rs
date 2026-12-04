use std::fmt;

use bevy::prelude::*;

#[cfg(feature = "render")]
use crate::material::TilesetMaterial;

/// The tile names and, with rendering enabled, the material of a tileset.
#[derive(Clone, Asset, TypePath)]
#[type_path = "bones_cubed::tileset::material"]
pub struct Tileset {
    /// The name of this tileset.
    name: String,

    /// The list of tile names defined in this tileset.
    tile_names: Vec<Box<str>>,

    /// The material of the tileset to use for rendering.
    #[cfg(feature = "render")]
    material: UntypedHandle,

    /// The name of the material type, used for error messages when the material
    /// type is incorrect.
    #[cfg(feature = "render")]
    material_name: Box<str>,
}

impl Tileset {
    /// Create a new tileset with the given name and tiles, and the material
    /// handle.
    #[cfg(feature = "render")]
    pub fn new<M: TilesetMaterial>(
        name: String,
        tile_names: Vec<Box<str>>,
        material: Handle<M>,
    ) -> Self {
        Self {
            name,
            tile_names,
            material: material.into(),
            material_name: M::name().into(),
        }
    }

    /// Create a new tileset with the given name and tile names, but with an
    /// untyped material handle.
    #[cfg(feature = "render")]
    pub(super) fn new_untyped(
        name: String,
        tile_names: Vec<Box<str>>,
        material: UntypedHandle,
        material_name: Box<str>,
    ) -> Self {
        Self {
            name,
            tile_names,
            material,
            material_name,
        }
    }

    #[cfg(not(feature = "render"))]
    pub(crate) fn from_names(name: String, tile_names: Vec<Box<str>>) -> Self {
        Self { name, tile_names }
    }

    /// Get the display name of the tileset, or a default name if it is not set.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Get the names of the tiles in the tileset.
    pub fn tile_names(&self) -> &[Box<str>] {
        &self.tile_names
    }

    /// Get the index of a tile by its name, or `None` if it does not exist.
    ///
    /// Note that this method is O(n) over the number of tiles, so it is not
    /// recommended to use it frequently. Indices never change after loading,
    /// so it is recommended to cache the index of a tile.
    pub fn tile_index(&self, name: &str) -> Option<u16> {
        self.tile_names
            .iter()
            .position(|n| n.as_ref() == name)
            .map(|i| i as u16)
    }

    /// Get the material of the tileset.
    #[cfg(feature = "render")]
    pub fn material(&self) -> &UntypedHandle {
        &self.material
    }

    /// Get the name of the material type of the tileset.
    #[cfg(feature = "render")]
    pub fn material_name(&self) -> &str {
        &self.material_name
    }
}

impl fmt::Display for Tileset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.name().fmt(f)
    }
}
