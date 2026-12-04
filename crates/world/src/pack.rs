use std::collections::BTreeMap;

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext, LoadedUntypedAsset, UntypedAssetId, UntypedHandle};
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bones_cubed_actor::asset::Actor;
use bones_cubed_block::asset::Block;
use bones_cubed_common::{ContentId, ContentIdError, ContentKind};
use bones_cubed_tileset::Tileset;
use ron::extensions::Extensions;
use semver::Version;
use serde::Deserialize;

use crate::fixed_actor::FixedActorTypes;

/// A `.pack` manifest and the assets it provides.
#[derive(Debug, Asset, TypePath)]
#[type_path = "bones_cubed::world::pack"]
pub struct Pack {
    name: Box<str>,
    version: Version,
    dependencies: BTreeMap<Box<str>, Version>,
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

    pub fn version(&self) -> &Version {
        &self.version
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
    version: Box<str>,
    #[serde(default)]
    dependencies: BTreeMap<Box<str>, Box<str>>,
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

        let version = parse_version(&layout.name, &layout.version)?;
        let dependencies = layout
            .dependencies
            .into_iter()
            .map(|(name, value)| parse_version(&name, &value).map(|version| (name, version)))
            .collect::<Result<_, _>>()?;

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
            version,
            dependencies,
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

fn parse_version(name: &str, value: &str) -> Result<Version, PackLoadError> {
    Version::parse(value).map_err(|source| PackLoadError::InvalidVersion {
        name: name.into(),
        value: value.into(),
        source,
    })
}

/// Tests pack compatibility using the major and minor versions.
pub fn version_is_compatible(available: &Version, required: &Version) -> bool {
    available.major == required.major
        && available.minor >= required.minor
        && (available.major != 0 || available.minor == required.minor)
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
    #[error("invalid version {value:?} for pack {name:?}: {source}")]
    InvalidVersion {
        name: Box<str>,
        value: Box<str>,
        source: semver::Error,
    },
}

/// Maps content IDs declared by loaded packs to Bevy handles and back.
#[derive(Default, Resource)]
pub struct ContentRegistry {
    by_id: HashMap<ContentId, UntypedHandle>,
    by_handle: HashMap<UntypedAssetId, ContentId>,
    packs: HashMap<Box<str>, Version>,
}

impl ContentRegistry {
    pub fn handle(&self, id: &ContentId) -> Option<&UntypedHandle> {
        self.by_id.get(id)
    }

    pub fn id(&self, handle: impl Into<UntypedAssetId>) -> Option<&ContentId> {
        self.by_handle.get(&handle.into())
    }

    pub fn contains_pack(&self, name: &str) -> bool {
        self.packs.contains_key(name)
    }

    /// Returns the version of a registered pack.
    pub fn pack_version(&self, name: &str) -> Option<&Version> {
        self.packs.get(name)
    }

    /// The content IDs declared by a registered pack.
    pub fn pack_content<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a ContentId> {
        self.by_id.keys().filter(move |id| id.pack() == name)
    }
}

pub(super) fn update_content_registry(
    packs: Res<Assets<Pack>>,
    wrappers: Res<Assets<LoadedUntypedAsset>>,
    server: Res<AssetServer>,
    mut registry: ResMut<ContentRegistry>,
    mut ready_ids: Local<HashSet<AssetId<Pack>>>,
) {
    let current_ids: HashSet<_> = packs
        .ids()
        .filter(|id| server.is_loaded_with_dependencies(*id))
        .collect();
    if !packs.is_changed() && !wrappers.is_changed() && *ready_ids == current_ids {
        return;
    }
    *ready_ids = current_ids;
    let available: BTreeMap<_, _> = ready_ids
        .iter()
        .filter_map(|id| packs.get(*id))
        .map(|pack| (pack.name(), pack))
        .collect();
    let mut valid = HashMap::new();
    let mut visiting = Vec::new();
    let mut updated = ContentRegistry::default();
    for pack in available.values() {
        if !validate_dependencies(pack, &available, &mut visiting, &mut valid) {
            continue;
        }
        updated
            .packs
            .insert(pack.name.clone(), pack.version.clone());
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

fn validate_dependencies<'a>(
    pack: &'a Pack,
    available: &BTreeMap<&str, &'a Pack>,
    visiting: &mut Vec<&'a str>,
    valid: &mut HashMap<&'a str, bool>,
) -> bool {
    if let Some(&result) = valid.get(pack.name()) {
        return result;
    }
    if let Some(start) = visiting.iter().position(|name| *name == pack.name()) {
        let mut cycle = visiting[start ..].to_vec();
        cycle.push(pack.name());
        error!("Pack dependency cycle: {}", cycle.join(" -> "));
        return false;
    }

    visiting.push(pack.name());
    let mut result = true;
    for (dependency, required) in &pack.dependencies {
        let name = pack.name();
        match available.get(dependency.as_ref()) {
            Some(other) if version_is_compatible(other.version(), required) => {
                if !validate_dependencies(other, available, visiting, valid) {
                    let found = other.version();
                    error!(
                        "Pack {name} requires {dependency} {required}, but available version {found} has invalid dependencies"
                    );
                    result = false;
                }
            }
            Some(other) => {
                let found = other.version();
                error!(
                    "Pack {name} requires {dependency} {required}, but available version {found} is incompatible"
                );
                result = false;
            }
            None => {
                error!("Pack {name} requires {dependency} {required}, but no version is available");
                result = false;
            }
        }
    }
    visiting.pop();
    valid.insert(pack.name(), result);
    result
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
