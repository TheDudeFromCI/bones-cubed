use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext};
use bevy::prelude::*;
use bones_cubed_common::{ContentIdError, ContentKind};

use crate::Tileset;
use crate::filelayout::TilesetFileLayout;

#[derive(Default, TypePath)]
pub(crate) struct TilesetLoader;

impl AssetLoader for TilesetLoader {
    type Asset = Tileset;
    type Settings = ();
    type Error = TilesetError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &(),
        ctx: &mut LoadContext<'_>,
    ) -> Result<Tileset, TilesetError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let layout = TilesetFileLayout::parse(&bytes)?;
        if !layout.size.is_power_of_two() || layout.size > 1024 {
            return Err(TilesetError::Size(layout.size));
        }
        if layout.tiles.is_empty() || layout.tiles.len() > usize::from(u16::MAX) {
            return Err(TilesetError::TileCount(layout.tiles.len()));
        }
        let mut names = Vec::with_capacity(layout.tiles.len());
        for tile in layout.tiles {
            tile.texture.resolve(ctx, ContentKind::Texture)?;
            names.push(tile.name.into());
        }
        Ok(Tileset::from_names(layout.name, names))
    }

    fn extensions(&self) -> &[&str] {
        &["tiles"]
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum TilesetError {
    #[error("could not read tileset: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid tileset: {0}")]
    Ron(#[from] ron::de::SpannedError),
    #[error("invalid texture reference: {0}")]
    Content(#[from] ContentIdError),
    #[error("unsupported tileset size {0}")]
    Size(u32),
    #[error("unsupported tileset tile count {0}")]
    TileCount(usize),
}
