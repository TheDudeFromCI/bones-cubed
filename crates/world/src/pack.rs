use std::any::TypeId;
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
        let mut assets = Vec::with_capacity(layout.assets.len());
        for id in &layout.assets {
            let path = id.resolve(ctx, id.kind())?;
            // Tilesets report and fall back from unavailable shaders. Keep a
            // slot in manifest order without making the whole pack fail.
            let handle = if id.kind() == ContentKind::Shader
                && ctx.load_builder().load_untyped_value(&path).await.is_err()
            {
                Handle::default()
            } else {
                ctx.load_builder().load_untyped(path)
            };
            assets.push(handle);
        }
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

#[derive(Default)]
pub(super) struct RegistryInputs {
    ready: HashSet<AssetId<Pack>>,
    loading: HashSet<Box<str>>,
    problems: HashSet<String>,
}

pub(super) fn update_content_registry(
    packs: Res<Assets<Pack>>,
    wrappers: Res<Assets<LoadedUntypedAsset>>,
    server: Res<AssetServer>,
    mut registry: ResMut<ContentRegistry>,
    mut previous: Local<RegistryInputs>,
) {
    let mut ready = HashSet::new();
    let mut loading = HashSet::new();
    let mut available = BTreeMap::new();
    let is_loading = |id: UntypedAssetId| {
        server.load_state(id).is_loading()
            || (server.is_loaded(id) && server.recursive_dependency_load_state(id).is_loading())
    };
    for (id, pack) in packs.iter() {
        if server.is_loaded_with_dependencies(id) {
            ready.insert(id);
            available.insert(pack.name(), pack);
        } else if is_loading(id.untyped()) {
            loading.insert(pack.name.clone());
        }
    }
    for name in available.values().flat_map(|pack| pack.dependencies.keys()) {
        if !available.contains_key(name.as_ref())
            && !loading.contains(name)
            && server
                .get_path_ids(format!("{name}/{name}.pack"))
                .into_iter()
                .any(|id| id.type_id() == TypeId::of::<Pack>() && is_loading(id))
        {
            loading.insert(name.clone());
        }
    }
    if !packs.is_changed()
        && !wrappers.is_changed()
        && previous.ready == ready
        && previous.loading == loading
    {
        return;
    }
    previous.ready = ready;
    previous.loading = loading;
    let mut problems = HashSet::new();
    let mut valid = HashMap::new();
    let mut visiting = Vec::new();
    let mut updated = ContentRegistry::default();
    for pack in available.values() {
        if validate_dependencies(
            pack,
            &available,
            &previous.loading,
            &mut visiting,
            &mut valid,
            &mut problems,
        ) != DependencyStatus::Ready
        {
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
    for problem in problems.difference(&previous.problems) {
        error!("{problem}");
    }
    previous.problems = problems;
    *registry = updated;
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum DependencyStatus {
    Ready,
    Loading,
    Invalid,
}

fn validate_dependencies<'a>(
    pack: &'a Pack,
    available: &BTreeMap<&str, &'a Pack>,
    loading: &HashSet<Box<str>>,
    visiting: &mut Vec<&'a str>,
    valid: &mut HashMap<&'a str, DependencyStatus>,
    problems: &mut HashSet<String>,
) -> DependencyStatus {
    use DependencyStatus::*;

    if let Some(&result) = valid.get(pack.name()) {
        return result;
    }
    if let Some(start) = visiting.iter().position(|name| *name == pack.name()) {
        let mut cycle = visiting[start ..].to_vec();
        cycle.push(pack.name());
        problems.insert(format!("Pack dependency cycle: {}", cycle.join(" -> ")));
        return Invalid;
    }

    let name = pack.name();
    visiting.push(name);
    let mut result = Ready;
    for (dependency, required) in &pack.dependencies {
        let status = match available.get(dependency.as_ref()) {
            Some(other) if version_is_compatible(other.version(), required) => {
                let status =
                    validate_dependencies(other, available, loading, visiting, valid, problems);
                if status == Invalid {
                    let found = other.version();
                    problems.insert(format!(
                        "Pack {name} requires {dependency} {required}, but available version {found} has invalid dependencies"
                    ));
                }
                status
            }
            Some(other) => {
                let found = other.version();
                problems.insert(format!(
                    "Pack {name} requires {dependency} {required}, but available version {found} is incompatible"
                ));
                Invalid
            }
            None if loading.contains(dependency) => Loading,
            None => {
                problems.insert(format!(
                    "Pack {name} requires {dependency} {required}, but no version is available"
                ));
                Invalid
            }
        };
        result = result.max(status);
    }
    visiting.pop();
    valid.insert(name, result);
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

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    use bevy::asset::AssetPlugin;
    use bevy::asset::io::memory::{Dir, MemoryAssetReader};
    use bevy::asset::io::{AssetSourceBuilder, AssetSourceId};
    use bevy::log::{tracing, tracing_subscriber};

    use super::*;

    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Log {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn waits_for_loading_dependencies_and_reports_persistent_errors_once() {
        let root = Dir::default();
        for (name, dependencies) in [
            ("base", r#"{}"#),
            ("dependent", r#"{"base": "1.0.0"}"#),
            ("missing", r#"{"absent": "1.0.0"}"#),
            ("incompatible", r#"{"base": "2.0.0"}"#),
        ] {
            root.insert_asset_text(
                Path::new(&format!("{name}/{name}.pack")),
                &format!(r#"Pack(name: "{name}", version: "1.0.0", dependencies: {dependencies})"#),
            );
        }
        let log = Log::default();
        let writer = log.clone();
        let _subscriber = tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .without_time()
                .with_ansi(false)
                .with_writer(move || writer.clone())
                .finish(),
        );

        let mut app = App::new();
        app.register_asset_source(
            AssetSourceId::Default,
            AssetSourceBuilder::new(move || Box::new(MemoryAssetReader { root: root.clone() })),
        )
        .add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Pack>()
        .init_asset_loader::<PackAssetLoader>()
        .init_resource::<ContentRegistry>();
        let update = app.world_mut().register_system(update_content_registry);
        let server = app.world().resource::<AssetServer>().clone();
        let packs = ["dependent", "missing", "incompatible"]
            .map(|name| server.load::<Pack>(format!("{name}/{name}.pack")));
        let start = Instant::now();
        while !packs
            .iter()
            .all(|pack| server.is_loaded_with_dependencies(pack.id()))
        {
            app.update();
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(2));
        }

        // The server records the request immediately. Asset tracking runs only
        // on app updates, so the registry must still see the base as loading.
        let base = server.load::<Pack>("base/base.pack");
        assert!(server.load_state(base.id()).is_loading());
        app.world_mut().run_system(update).unwrap();
        assert!(
            !app.world()
                .resource::<ContentRegistry>()
                .contains_pack("dependent")
        );
        assert!(!String::from_utf8_lossy(&log.0.lock().unwrap()).contains("requires base"));

        let start = Instant::now();
        while !server.is_loaded_with_dependencies(base.id()) {
            app.update();
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(2));
        }
        for _ in 0 .. 3 {
            app.world_mut().resource_mut::<Assets<Pack>>().set_changed();
            app.world_mut().run_system(update).unwrap();
        }
        let registry = app.world().resource::<ContentRegistry>();
        assert!(registry.contains_pack("dependent"));
        assert!(!registry.contains_pack("missing"));
        assert!(!registry.contains_pack("incompatible"));

        let bytes = log.0.lock().unwrap();
        let messages = String::from_utf8_lossy(&bytes);
        assert!(!messages.contains("Pack dependent requires"));
        assert_eq!(messages.matches("Pack missing requires absent").count(), 1);
        assert_eq!(
            messages.matches("Pack incompatible requires base").count(),
            1
        );
    }
}
