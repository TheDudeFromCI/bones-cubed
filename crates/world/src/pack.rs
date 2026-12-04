use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext, LoadedUntypedAsset, UntypedAssetId, UntypedHandle};
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bones_cubed_actor::asset::Actor;
use bones_cubed_block::asset::Block;
use bones_cubed_common::{ContentId, ContentIdError, ContentKind};
use bones_cubed_tileset::Tileset;
use ron::extensions::Extensions;
use serde::Deserialize;

use crate::fixed_actor::FixedActorTypes;

/// A `.pack` manifest and the assets it provides.
#[derive(Debug, Asset, TypePath)]
#[type_path = "bones_cubed::world::pack"]
pub struct Pack {
    name: Box<str>,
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
    ids: Vec<ContentId>,
}

impl Pack {
    pub fn name(&self) -> &str {
        &self.name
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

#[derive(Deserialize)]
#[serde(rename = "Pack", deny_unknown_fields)]
struct PackFileLayout {
    name: Box<str>,
    version: Option<Box<str>>,
    description: Option<Box<str>>,
    #[serde(default)]
    blocks: Vec<ContentId>,
    #[serde(default)]
    actors: Vec<ContentId>,
    #[serde(default)]
    tilesets: Vec<ContentId>,
    #[serde(default)]
    assets: Vec<ContentId>,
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
        let folder = ctx.path().path().parent().and_then(|folder| {
            (folder.components().count() == 1)
                .then(|| folder.to_str())
                .flatten()
        });
        if folder != Some(&layout.name)
            || format!("<block:{}:validation>", layout.name)
                .parse::<ContentId>()
                .is_err()
        {
            return Err(PackLoadError::InvalidName(layout.name));
        }

        let ids: Vec<_> = [
            &layout.blocks,
            &layout.actors,
            &layout.tilesets,
            &layout.assets,
        ]
        .into_iter()
        .flatten()
        .cloned()
        .collect();
        for id in &ids {
            if id.pack() != &*layout.name {
                return Err(PackLoadError::ForeignAsset(id.clone()));
            }
        }
        let assets = layout
            .assets
            .iter()
            .map(|id| {
                let path = id.resolve(ctx, id.kind())?;
                Ok::<_, ContentIdError>(ctx.load_builder().load_untyped(path))
            })
            .collect::<Result<_, _>>()?;
        Ok(Pack {
            name: layout.name,
            version: layout.version,
            description: layout.description,
            blocks: load_assets(ctx, &layout.blocks, ContentKind::Block)?,
            actors: load_assets(ctx, &layout.actors, ContentKind::Actor)?,
            tilesets: load_assets(ctx, &layout.tilesets, ContentKind::Tileset)?,
            assets,
            ids,
        })
    }

    fn extensions(&self) -> &[&str] {
        &["pack"]
    }
}

fn load_assets<A: Asset>(
    ctx: &mut LoadContext<'_>,
    ids: &[ContentId],
    expected: ContentKind,
) -> Result<Vec<Handle<A>>, ContentIdError> {
    ids.iter()
        .map(|id| id.resolve(ctx, expected).map(|path| ctx.load(path)))
        .collect()
}

#[derive(Debug, thiserror::Error)]
pub(super) enum PackLoadError {
    #[error("failed to read pack: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid pack: {0}")]
    Parse(#[from] ron::de::SpannedError),
    #[error("invalid content reference in pack: {0}")]
    Path(#[from] ContentIdError),
    #[error("pack name {0:?} must be valid and match its folder directly under the asset root")]
    InvalidName(Box<str>),
    #[error("pack lists an asset outside its own folder: {0}")]
    ForeignAsset(ContentId),
}

/// Maps content IDs declared by loaded packs to Bevy handles and back.
#[derive(Default, Resource)]
pub struct ContentRegistry {
    by_id: HashMap<ContentId, UntypedHandle>,
    by_handle: HashMap<UntypedAssetId, ContentId>,
    packs: HashSet<Box<str>>,
}

impl ContentRegistry {
    pub fn handle(&self, id: &ContentId) -> Option<&UntypedHandle> {
        self.by_id.get(id)
    }

    pub fn id(&self, handle: impl Into<UntypedAssetId>) -> Option<&ContentId> {
        self.by_handle.get(&handle.into())
    }

    pub fn contains_pack(&self, name: &str) -> bool {
        self.packs.contains(name)
    }
}

pub(super) fn update_content_registry(
    packs: Res<Assets<Pack>>,
    wrappers: Res<Assets<LoadedUntypedAsset>>,
    mut registry: ResMut<ContentRegistry>,
) {
    if !packs.is_changed() && !wrappers.is_changed() {
        return;
    }
    let mut updated = ContentRegistry::default();
    for (_, pack) in packs.iter() {
        updated.packs.insert(pack.name.clone());
        let handles = pack
            .blocks
            .iter()
            .cloned()
            .map(Handle::untyped)
            .chain(pack.actors.iter().cloned().map(Handle::untyped))
            .chain(pack.tilesets.iter().cloned().map(Handle::untyped))
            .map(Some)
            .chain(
                pack.assets
                    .iter()
                    .map(|wrapper| wrappers.get(wrapper).map(|asset| asset.handle.clone())),
            );
        for (id, handle) in pack.ids.iter().zip(handles) {
            if let Some(handle) = handle {
                updated.by_handle.insert(handle.id(), id.clone());
                updated.by_id.insert(id.clone(), handle);
            }
        }
    }
    *registry = updated;
}

#[cfg(not(feature = "render"))]
#[derive(Asset, TypePath)]
pub(super) struct HeadlessPackAsset;

#[cfg(not(feature = "render"))]
#[derive(Default, TypePath)]
pub(super) struct HeadlessPackAssetLoader;

#[cfg(not(feature = "render"))]
impl AssetLoader for HeadlessPackAssetLoader {
    type Asset = HeadlessPackAsset;
    type Settings = ();
    type Error = std::convert::Infallible;

    async fn load(
        &self,
        _: &mut dyn Reader,
        _: &(),
        _: &mut LoadContext<'_>,
    ) -> Result<Self::Asset, Self::Error> {
        // The asset reader opened the file. Keep its identity available without
        // decoding pixels or compiling a shader.
        Ok(HeadlessPackAsset)
    }

    fn extensions(&self) -> &[&str] {
        &["png", "wesl"]
    }
}
