use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext, LoadedUntypedAsset};
use bevy::prelude::*;
use bones_cubed_actor::asset::Actor;
use bones_cubed_block::asset::Block;
use bones_cubed_common::asset::{ContextRelativePathEtx, RelativePathError};
use bones_cubed_tileset::material::Tileset;
use ron::extensions::Extensions;
use serde::Deserialize;

use crate::fixed_actor::FixedActorTypes;

/// A `.pack` manifest and the assets it provides.
#[derive(Debug, Asset, TypePath)]
#[type_path = "bones_cubed::world::pack"]
pub struct Pack {
    name: Option<Box<str>>,
    version: Option<Box<str>>,
    description: Option<Box<str>>,
    #[dependency]
    blocks: Vec<Handle<Block>>,
    #[dependency]
    actors: Vec<Handle<Actor>>,
    #[dependency]
    tilesets: Vec<Handle<Tileset>>,
    #[dependency]
    assets: Vec<Handle<LoadedUntypedAsset>>,
}

impl Pack {
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    pub fn blocks(&self) -> &[Handle<Block>] {
        &self.blocks
    }

    pub fn actors(&self) -> &[Handle<Actor>] {
        &self.actors
    }

    pub fn tilesets(&self) -> &[Handle<Tileset>] {
        &self.tilesets
    }

    /// Additional assets. Each loaded wrapper holds the asset's untyped handle.
    pub fn assets(&self) -> &[Handle<LoadedUntypedAsset>] {
        &self.assets
    }

    /// Prepares the palette in file order, with blocks followed by actors.
    /// Returns `None` until all actor definitions are available. Use Bevy's
    /// dependency load state to wait for blocks, models and textures as well.
    pub fn resolve_placement(
        &self,
        actors: &Assets<Actor>,
        blocks: &mut Assets<Block>,
        fixed_types: &mut FixedActorTypes,
    ) -> Option<Vec<PlacementEntry>> {
        let definitions = self
            .actors
            .iter()
            .map(|handle| actors.get(handle).map(|actor| (handle, actor)))
            .collect::<Option<Vec<_>>>()?;

        let block_entries = self.blocks.iter().cloned().map(PlacementEntry::Block);
        let actor_entries = definitions.into_iter().map(|(handle, actor)| {
            if actor.is_fixed() {
                PlacementEntry::Block(fixed_types.register_sized(
                    blocks,
                    handle.clone(),
                    actor.name(),
                    actor.size(),
                ))
            } else {
                PlacementEntry::DynamicActor(handle.clone())
            }
        });
        Some(block_entries.chain(actor_entries).collect())
    }
}

/// A definition ready for use in a placement palette.
#[derive(Debug, Clone)]
pub enum PlacementEntry {
    /// A regular block or the backing block for a fixed actor.
    Block(Handle<Block>),
    /// A standalone actor to spawn as an `ActorInstance`.
    DynamicActor(Handle<Actor>),
}

#[derive(Default, Deserialize)]
#[serde(rename = "Pack", default, deny_unknown_fields)]
struct PackFileLayout {
    name: Option<Box<str>>,
    version: Option<Box<str>>,
    description: Option<Box<str>>,
    blocks: Vec<String>,
    actors: Vec<String>,
    tilesets: Vec<String>,
    assets: Vec<String>,
}

#[derive(Default, TypePath)]
#[type_path = "bones_cubed::world::pack"]
pub(super) struct PackAssetLoader;

impl AssetLoader for PackAssetLoader {
    type Asset = Pack;
    type Settings = ();
    type Error = PackLoadError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &Self::Settings,
        ctx: &mut LoadContext<'_>,
    ) -> Result<Self::Asset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let layout: PackFileLayout = ron::Options::default()
            .with_default_extension(Extensions::IMPLICIT_SOME)
            .from_bytes(&bytes)?;
        let assets = layout
            .assets
            .iter()
            .map(|path| {
                let path = ctx.get_relative_path(path)?;
                Ok::<_, RelativePathError>(ctx.load_builder().load_untyped(path))
            })
            .collect::<Result<_, _>>()?;
        Ok(Pack {
            name: layout.name,
            version: layout.version,
            description: layout.description,
            blocks: load_assets(ctx, &layout.blocks)?,
            actors: load_assets(ctx, &layout.actors)?,
            tilesets: load_assets(ctx, &layout.tilesets)?,
            assets,
        })
    }

    fn extensions(&self) -> &[&str] {
        &["pack"]
    }
}

fn load_assets<A: Asset>(
    ctx: &mut LoadContext<'_>,
    paths: &[String],
) -> Result<Vec<Handle<A>>, RelativePathError> {
    paths
        .iter()
        .map(|path| ctx.get_relative_path(path).map(|path| ctx.load(path)))
        .collect()
}

#[derive(Debug, thiserror::Error)]
pub(super) enum PackLoadError {
    #[error("failed to read pack: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid pack: {0}")]
    Parse(#[from] ron::de::SpannedError),
    #[error("invalid path in pack: {0}")]
    Path(#[from] RelativePathError),
}
