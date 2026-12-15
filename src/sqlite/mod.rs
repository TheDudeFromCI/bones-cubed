//! Asynchronous persistence for editable SQLite worlds.

mod chunk_data;
mod chunk_edit;
#[cfg(feature = "sqlite-raw")]
pub mod raw;
mod runtime;
mod storage;
mod streaming;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use bevy::prelude::*;
use bevy::tasks::Task;
use crossbeam_channel::{Receiver, Sender, unbounded};

pub use self::chunk_data::ChunkData;
pub use self::chunk_edit::ChunkEdit;
use self::storage::{ActorRow, LoadBatch, Manifest, SaveBatch, Settings, Storage};
pub use self::storage::{MAX_CHUNK_COORD, MIN_CHUNK_COORD, chunk_from_key, chunk_key};
pub use self::streaming::{
    AnchorPosition,
    ChunkLoadAnchor,
    ChunkStreaming,
    ChunkUnloadAnchor,
    ChunkUnloading,
    StreamRadius,
    UnloadRadius,
};
use crate::actor::ActorUuid;
use crate::block::asset::Block;
use crate::common::{ContentId, ContentIdError};
use crate::edit::queue::{ChunkSource, EditAppExt};
use crate::world::bounds::WorldBounds;
use crate::world::chunk::BChunk;
use crate::world::generator::{GeneratorError, WorldGenerator};
use crate::world::pack::Pack;
use crate::world::pos::{BlockPos, ChunkPos};

type Result<T> = std::result::Result<T, WorldFileError>;

/// The default file extension for SQLite worlds, without the leading dot.
pub const EXTENSION: &str = "b3world";

#[derive(Debug, thiserror::Error)]
pub enum WorldFileError {
    #[error("SQLite world I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("SQLite world database: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("world JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("world content ID: {0}")]
    Content(#[from] ContentIdError),
    #[error("unsupported SQLite world format version {0}")]
    Version(i64),
    #[error("invalid world data: {0}")]
    Invalid(&'static str),
    #[error("invalid pack version in world manifest: {0}")]
    PackVersion(#[from] semver::Error),
    #[error("world pack requirements failed:\n{0}")]
    Manifest(String),
    #[error("the SQLite world did not open successfully")]
    NotOpen,
    #[error("no loaded pack provides {0}")]
    MissingContent(ContentId),
    #[error("asset {0:?} has no content ID from a loaded pack")]
    UnlistedAsset(bevy::asset::UntypedAssetId),
    #[error("asset {0} failed to load: {1}")]
    AssetFailed(ContentId, String),
    #[error("world has no chunk at {0}")]
    MissingChunk(ChunkPos),
    #[error("a chunk is already loaded at {0}")]
    AlreadyLoaded(ChunkPos),
    #[error("entity {0:?} is not a loaded BWorld")]
    MissingWorld(Entity),
    #[error("fixed actor cannot be restored at {0}")]
    Footprint(BlockPos),
    #[error("the SQLite worker disconnected")]
    Disconnected,
    #[error("invalid world setting {key:?}: {message}")]
    Setting { key: String, message: String },
    #[error("world generator: {0}")]
    Generator(#[from] GeneratorError),
    #[error("cannot create chunk {0}: bones3.lock-chunks is true")]
    ChunksLocked(ChunkPos),
    #[error(
        "cannot create chunk {0}: it is outside bones3.max-world-size or the coordinates a world file can store"
    )]
    OutOfBounds(ChunkPos),
}

/// Keys of the world settings Bones³ reads. Other keys under `bones3.` are
/// reserved; keys without that prefix belong to apps.
pub mod keys {
    /// `true` stops new chunks being created. Default `false`.
    pub const LOCK_CHUNKS: &str = "bones3.lock-chunks";
    /// The [`WorldBounds`](crate::world::bounds::WorldBounds) new chunks are
    /// created in, or `null` for no limit. Default `null`.
    pub const MAX_WORLD_SIZE: &str = "bones3.max-world-size";
    /// The kind of the world generator. Unset means new chunks are air.
    pub const GENERATOR: &str = "bones3.generator";
    /// Prefix of the world generator's parameters.
    pub const GENERATOR_PARAMETER: &str = "bones3.generator.";
}

/// A chunk or actor with changes that have yet to be saved.
#[derive(Clone, Copy, Debug, Component)]
pub struct Unsaved {
    first_modified: Duration,
    last_modified: Duration,
}

/// Opt-in settings for saving changed chunks and actors.
#[derive(Clone, Copy, Debug)]
pub struct AutoSave {
    /// Wait this long after the most recent change.
    pub delay: Duration,
    /// Save after this much time even when changes continue.
    pub max_delay: Duration,
    /// Maximum number of chunks and actors in a scheduled transaction.
    pub max_batch_size: NonZeroUsize,
}

/// Installs the ECS side of the asynchronous SQLite API.
pub struct SqliteWorldPlugin;

impl Plugin for SqliteWorldPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Last, runtime::update)
            .add_observer(runtime::record_deletion)
            .add_chunk_source::<SqliteWorld>();
        streaming::build(app);
    }
}

/// Identifies a queued save or load operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequestId(u64);

/// Result of an operation requested through a [`SqliteWorld`].
#[derive(Debug)]
pub enum WorldFileEvent {
    Opened(Result<()>),
    Saved(RequestId, Result<()>),
    /// Reported by [`SqliteWorld::load`] and [`SqliteWorld::request_chunk`]
    /// with the chunk entity.
    Loaded(RequestId, Result<Entity>),
    Unloaded(RequestId, Result<()>),
    /// The world closed. On success, every chunk and actor of the world has
    /// been unloaded and the file is no longer open.
    Closed(RequestId, Result<()>),
    /// The actor's footprint could not be restored when its chunks loaded.
    FixedActorFailed(RequestId, WorldFileError),
    /// Reported by `SqliteWorld::execute_raw` (`sqlite-raw` feature). It is
    /// always declared, so enabling the feature cannot break a `match`.
    Raw(RequestId, Result<()>),
}

/// How to handle missing or incompatible content in a saved pack.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PackLoadMode {
    #[default]
    Safe,
    Force,
}

/// Overrides the default pack mode, names pack handles to wait for, and
/// chooses the air block.
#[derive(Default)]
pub struct PackLoadOptions {
    default_mode: PackLoadMode,
    modes: HashMap<String, PackLoadMode>,
    wait_for: Vec<Handle<Pack>>,
    sources: Vec<String>,
    air: Option<Handle<Block>>,
}

impl PackLoadOptions {
    pub fn with_default_mode(mut self, mode: PackLoadMode) -> Self {
        self.default_mode = mode;
        self
    }

    pub fn with_mode(mut self, name: impl Into<String>, mode: PackLoadMode) -> Self {
        self.modes.insert(name.into(), mode);
        self
    }

    /// Also wait for a pack requested from a nonstandard path or asset source.
    pub fn with_pack(mut self, pack: Handle<Pack>) -> Self {
        self.wait_for.push(pack);
        self
    }

    /// Also look for the world's packs at `<source>://<name>/<name>.pack`.
    /// Opening always looks at `<name>/<name>.pack` on the default asset
    /// source, and waits for any of those packs that is loading.
    pub fn with_pack_source(mut self, source: impl Into<String>) -> Self {
        self.sources.push(source.into());
        self
    }

    /// Uses this block instead of the built-in `<block:bones3:air>` when
    /// saving one-cell markers and replacing missing blocks.
    pub fn with_air(mut self, air: Handle<Block>) -> Self {
        self.air = Some(air);
        self
    }

    fn mode(&self, name: &str) -> PackLoadMode {
        self.modes.get(name).copied().unwrap_or(self.default_mode)
    }
}

enum OpenState {
    Opening,
    Validating(Manifest),
    Ready(Arc<HashSet<ContentId>>),
    Failed,
    /// Waiting for the worker threads to stop.
    Closing(RequestId),
    Closed,
}

/// Connects a world to a SQLite file. Insert it on the [`BWorld`] entity it
/// saves and loads, keep required pack handles alive, and poll results from
/// it. Each world can have its own file open at the same time.
///
/// [`BWorld`]: crate::world::world::BWorld
#[derive(Component)]
pub struct SqliteWorld {
    /// The entity this file is inserted on, set before each update.
    world: Entity,
    /// Set from the pack options, or from the built-in air on the first update.
    air: Option<Handle<Block>>,
    open_state: OpenState,
    pack_options: PackLoadOptions,
    jobs: Sender<Job>,
    reads: Sender<ReadJob>,
    replies: Receiver<Reply>,
    next_id: u64,
    requests: VecDeque<(RequestId, Request)>,
    events: VecDeque<WorldFileEvent>,
    loading: HashMap<RequestId, ChunkPos>,
    /// New chunks being filled by the world generator on the async compute
    /// task pool.
    generating: HashMap<RequestId, (ChunkPos, Task<BChunk>)>,
    awaiting_assets: Vec<(RequestId, LoadBatch)>,
    awaiting_footprint: Vec<runtime::PendingFixed>,
    live_actors: HashMap<Entity, runtime::LiveActor>,
    fixed_rows: HashMap<ActorUuid, ActorRow>,
    saved_actor_chunks: HashMap<ActorUuid, ChunkPos>,
    pending_deletes: HashSet<ActorUuid>,
    pending_chunk_deletes: HashSet<ChunkPos>,
    chunk_index: HashSet<ChunkPos>,
    /// Every setting, including changes that are not saved yet.
    settings: BTreeMap<String, String>,
    /// Changed settings to write with the next save. `None` removes one.
    unsaved_settings: Settings,
    /// When the oldest unsaved setting change was seen by the runtime.
    settings_changed_at: Option<Duration>,
    lock_chunks: bool,
    bounds: Option<WorldBounds>,
    generator: Option<Arc<dyn WorldGenerator>>,
    /// Names of the packs in the world file's manifest.
    manifest_packs: BTreeSet<String>,
    /// Chunk requests made for edit queues, whose results are not reported.
    silent: HashSet<RequestId>,
    /// Loads and unloads made by chunk streaming. Their results are not
    /// reported; failures are logged.
    streamed: HashSet<RequestId>,
    /// The worker threads have stopped and closed their connections.
    worker_stopped: bool,
    saves: HashMap<RequestId, runtime::InFlightSave>,
    auto_save: Option<AutoSave>,
    tracked_changes: bool,
}

enum Request {
    Save(SaveSelection),
    Load(ChunkPos),
    Unload(ChunkPos),
    /// Load the chunk if the file has it, otherwise create it.
    Chunk(ChunkPos),
    Close,
    #[cfg(feature = "sqlite-raw")]
    Raw(raw::RawJob),
}

enum SaveSelection {
    World,
    Chunks(Vec<ChunkPos>),
    Actors,
    Entities {
        chunks: Vec<ChunkPos>,
        actors: Vec<Entity>,
    },
}

enum Job {
    Save(RequestId, SaveBatch),
    DeleteMissing(ReadJob),
    #[cfg(feature = "sqlite-raw")]
    Raw(RequestId, raw::RawJob),
}

struct ReadJob(RequestId, ChunkPos, Arc<HashSet<ContentId>>);

/// What the worker reads when the file opens.
struct OpenedFile {
    manifest: Manifest,
    chunks: Vec<ChunkPos>,
    settings: BTreeMap<String, String>,
}

enum Reply {
    Opened(Result<OpenedFile>),
    /// The worker threads stopped and closed their connections.
    Closed,
    Saved(RequestId, Result<()>),
    Loaded(RequestId, Result<LoadBatch>),
    #[cfg(feature = "sqlite-raw")]
    Raw(RequestId, Result<()>),
}

impl SqliteWorld {
    /// Opens or creates a world on a worker thread. One-cell markers placed
    /// directly into a chunk are saved as the built-in `<block:bones3:air>`.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        Self::open_with_options(path, PackLoadOptions::default())
    }

    /// Opens a world with explicit pack load options.
    pub fn open_with_options(
        path: impl Into<PathBuf>,
        pack_options: PackLoadOptions,
    ) -> Result<Self> {
        Self::start(path.into(), pack_options, true)
    }

    /// Opens an existing world without creating or initializing a file.
    /// Supported older world versions are still migrated on open.
    pub fn open_existing(path: impl Into<PathBuf>, pack_options: PackLoadOptions) -> Result<Self> {
        Self::start(path.into(), pack_options, false)
    }

    fn start(path: PathBuf, mut pack_options: PackLoadOptions, create: bool) -> Result<Self> {
        let (jobs, input) = unbounded();
        let (output, replies) = unbounded();
        let (reads, read_input) = unbounded::<ReadJob>();
        let writes = jobs.clone();
        thread::Builder::new()
            .name("bones-cubed-sqlite".into())
            .spawn(move || {
                let stopped = output.clone();
                // Every exit path reports that the worker stopped, so closing
                // a world that failed to open can complete too.
                (move || {
                    let mut storage = match Storage::open(&path, create) {
                        Ok(storage) => storage,
                        Err(error) => {
                            let _ = output.send(Reply::Opened(Err(error)));
                            return;
                        }
                    };
                    let opened = (|| {
                        Ok(OpenedFile {
                            manifest: storage.manifest()?,
                            chunks: storage.chunk_positions()?,
                            settings: storage.settings()?,
                        })
                    })();
                    let manifest = match opened {
                        Ok(manifest) => manifest,
                        Err(error) => {
                            let _ = output.send(Reply::Opened(Err(error)));
                            return;
                        }
                    };
                    let mut reader = match Storage::open_reader(&path) {
                        Ok(reader) => reader,
                        Err(error) => {
                            let _ = output.send(Reply::Opened(Err(error)));
                            return;
                        }
                    };
                    let read_output = output.clone();
                    let reader = match thread::Builder::new()
                        .name("bones-cubed-sqlite-reader".into())
                        .spawn(move || {
                            while let Ok(ReadJob(id, pos, missing)) = read_input.recv() {
                                let result = reader.load(pos, &missing, false);
                                let reply = match result {
                                    Ok(batch) if !batch.deleted_actors.is_empty() => {
                                        // Only the writer deletes rows. Re-read
                                        // in its transaction before applying
                                        // changes.
                                        if writes
                                            .send(Job::DeleteMissing(ReadJob(id, pos, missing)))
                                            .is_ok()
                                        {
                                            continue;
                                        }
                                        Reply::Loaded(id, Err(WorldFileError::Disconnected))
                                    }
                                    result => Reply::Loaded(id, result),
                                };
                                if read_output.send(reply).is_err() {
                                    break;
                                }
                            }
                        }) {
                        Ok(reader) => reader,
                        Err(error) => {
                            let _ = output.send(Reply::Opened(Err(error.into())));
                            return;
                        }
                    };
                    if output.send(Reply::Opened(Ok(manifest))).is_err() {
                        return;
                    }
                    while let Ok(job) = input.recv() {
                        let reply = match job {
                            Job::Save(id, batch) => Reply::Saved(id, storage.save(batch)),
                            Job::DeleteMissing(ReadJob(id, pos, force_missing)) => {
                                Reply::Loaded(id, storage.load(pos, &force_missing, true))
                            }
                            #[cfg(feature = "sqlite-raw")]
                            Job::Raw(id, job) => Reply::Raw(id, storage.execute_raw(job)),
                        };
                        // Keep writing after the file is dropped, so every
                        // write already sent still commits.
                        let _ = output.send(reply);
                    }
                    // Both job senders are gone once the reader stops, so the
                    // reader has already finished or is about to.
                    drop(input);
                    drop(storage);
                    let _ = reader.join();
                })();
                let _ = stopped.send(Reply::Closed);
            })?;
        Ok(Self {
            world: Entity::PLACEHOLDER,
            air: pack_options.air.take(),
            open_state: OpenState::Opening,
            pack_options,
            jobs,
            reads,
            replies,
            next_id: 0,
            requests: VecDeque::new(),
            events: VecDeque::new(),
            loading: HashMap::new(),
            generating: HashMap::new(),
            awaiting_assets: Vec::new(),
            awaiting_footprint: Vec::new(),
            live_actors: HashMap::new(),
            fixed_rows: HashMap::new(),
            saved_actor_chunks: HashMap::new(),
            pending_deletes: HashSet::new(),
            pending_chunk_deletes: HashSet::new(),
            chunk_index: HashSet::new(),
            settings: BTreeMap::new(),
            unsaved_settings: Settings::new(),
            settings_changed_at: None,
            lock_chunks: false,
            bounds: None,
            generator: None,
            manifest_packs: BTreeSet::new(),
            silent: HashSet::new(),
            streamed: HashSet::new(),
            worker_stopped: false,
            saves: HashMap::new(),
            auto_save: None,
            tracked_changes: false,
        })
    }

    /// Enables auto-save with these settings, or disables it with `None`.
    pub fn set_auto_save(&mut self, settings: Option<AutoSave>) {
        self.auto_save = settings;
    }

    /// Queues dirty chunks and any chunks sharing their fixed actor footprints.
    pub fn save_world(&mut self) -> RequestId {
        self.request(Request::Save(SaveSelection::World))
    }

    /// Queues the requested chunks and any chunks sharing their fixed actor
    /// footprints.
    pub fn save_chunks(&mut self, chunks: impl IntoIterator<Item = ChunkPos>) -> RequestId {
        self.request(Request::Save(SaveSelection::Chunks(
            chunks.into_iter().collect(),
        )))
    }

    /// Queues new and modified actors for persistence.
    pub fn save_actors(&mut self) -> RequestId {
        self.request(Request::Save(SaveSelection::Actors))
    }

    /// Whether a save is queued or being written, including auto-saves and
    /// the saves of unloading and closing.
    pub fn is_saving(&self) -> bool {
        !self.saves.is_empty()
            || self
                .requests
                .iter()
                .any(|(_, request)| matches!(request, Request::Save(_)))
    }

    /// Whether settings or deletions are waiting for the next save. Changed
    /// chunks and actors are marked with [`Unsaved`] instead.
    pub fn has_unsaved_changes(&self) -> bool {
        !self.unsaved_settings.is_empty()
            || !self.pending_deletes.is_empty()
            || !self.pending_chunk_deletes.is_empty()
    }

    /// Queues loading a chunk and the actors anchored in it.
    pub fn load(&mut self, chunk: ChunkPos) -> RequestId {
        self.request(Request::Load(chunk))
    }

    /// Makes sure a chunk is loaded, and reports it with
    /// [`WorldFileEvent::Loaded`]. A chunk that is already loaded is reported
    /// as it is. A chunk the file has is loaded, like [`Self::load`].
    /// Otherwise a new chunk is created, filled by the world's
    /// [generator](Self::generator) (or left as air), and flagged
    /// [`Unsaved`]. The generator runs on Bevy's async compute task pool, so
    /// a generated chunk is spawned on a later update.
    ///
    /// Creating a chunk fails with [`WorldFileError::ChunksLocked`] when
    /// `bones3.lock-chunks` is `true`, and with
    /// [`WorldFileError::OutOfBounds`] outside `bones3.max-world-size`.
    /// Loading a chunk the file has is never refused.
    pub fn request_chunk(&mut self, chunk: ChunkPos) -> RequestId {
        self.request(Request::Chunk(chunk))
    }

    /// Unloads a chunk and its actors while keeping their saved rows.
    pub fn unload(&mut self, chunk: ChunkPos) -> RequestId {
        self.request(Request::Unload(chunk))
    }

    /// Saves pending changes if auto-save is enabled, unloads every chunk and
    /// actor of the world, and closes the file. Requests made before this one
    /// finish first. Requests made after it fail with
    /// [`WorldFileError::NotOpen`]. The world entity itself is not despawned.
    ///
    /// When auto-save is disabled, unsaved changes are discarded with a
    /// warning. Remove the component after [`WorldFileEvent::Closed`].
    pub fn close(&mut self) -> RequestId {
        self.request(Request::Close)
    }

    /// Whether the world file has a saved chunk at this position. This reads
    /// an index kept in memory, filled when the world opens and updated by
    /// saves and deletions. It is empty until the world has opened.
    pub fn contains_chunk(&self, pos: ChunkPos) -> bool {
        self.chunk_index.contains(&pos)
    }

    /// Every chunk position saved in the world file, in no particular order.
    /// See [`Self::contains_chunk`].
    pub fn chunk_positions(&self) -> impl ExactSizeIterator<Item = ChunkPos> + '_ {
        self.chunk_index.iter().copied()
    }

    /// The value of a world setting, including changes not saved yet. Settings
    /// are read when the world opens; there are none before then.
    pub fn setting(&self, key: &str) -> Option<&str> {
        self.settings.get(key).map(String::as_str)
    }

    /// Every world setting, in key order.
    pub fn settings(&self) -> impl Iterator<Item = (&str, &str)> {
        self.settings
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }

    /// Sets a world setting. It is written to the file with the next save,
    /// including auto-saves. Keys without the `bones3.` prefix are free for
    /// apps. `bones3.` keys are checked and take effect at once; set the
    /// generator with [`Self::set_generator`].
    pub fn set_setting(&mut self, key: impl Into<String>, value: impl Into<String>) -> Result<()> {
        let (key, value) = (key.into(), value.into());
        self.check_open()?;
        match key.as_str() {
            keys::LOCK_CHUNKS => self.lock_chunks = parse_lock(&value)?,
            keys::MAX_WORLD_SIZE => self.bounds = parse_bounds(&value)?,
            _ if key == keys::GENERATOR || key.starts_with(keys::GENERATOR_PARAMETER) => {
                return Err(setting_error(&key, "use SqliteWorld::set_generator"));
            }
            _ if key.starts_with("bones3.") => {
                return Err(setting_error(&key, "unknown Bones³ setting"));
            }
            _ => {}
        }
        self.write_setting(key, Some(value));
        Ok(())
    }

    /// Removes a world setting with the next save. A `bones3.` setting
    /// returns to its default.
    pub fn remove_setting(&mut self, key: &str) -> Result<()> {
        self.check_open()?;
        match key {
            keys::LOCK_CHUNKS => self.lock_chunks = false,
            keys::MAX_WORLD_SIZE => self.bounds = None,
            _ if key == keys::GENERATOR || key.starts_with(keys::GENERATOR_PARAMETER) => {
                return Err(setting_error(key, "use SqliteWorld::set_generator"));
            }
            _ => {}
        }
        if self.settings.contains_key(key) {
            self.write_setting(key.to_owned(), None);
        }
        Ok(())
    }

    /// Whether new chunks are locked (`bones3.lock-chunks`).
    pub fn chunks_locked(&self) -> bool {
        self.lock_chunks
    }

    /// Sets `bones3.lock-chunks`. See [`Self::set_setting`].
    pub fn set_chunks_locked(&mut self, locked: bool) -> Result<()> {
        self.set_setting(keys::LOCK_CHUNKS, locked.to_string())
    }

    /// The bounds new chunks are created in (`bones3.max-world-size`), or
    /// `None` for no limit.
    pub fn bounds(&self) -> Option<WorldBounds> {
        self.bounds
    }

    /// Sets `bones3.max-world-size`, in the two-corner form, or `null` for
    /// `None`. Chunks already outside the new bounds stay. See
    /// [`Self::set_setting`].
    pub fn set_bounds(&mut self, bounds: Option<WorldBounds>) -> Result<()> {
        let value = bounds.map_or_else(|| "null".to_owned(), |bounds| bounds.to_string());
        self.set_setting(keys::MAX_WORLD_SIZE, value)
    }

    /// The generator that fills new chunks, if the world has one.
    pub fn generator(&self) -> Option<&Arc<dyn WorldGenerator>> {
        self.generator.as_ref()
    }

    /// Sets the world generator, or removes it with `None` so new chunks are
    /// air. Its kind and parameters are saved as `bones3.generator` settings
    /// with the next save. When the world opens again, the generator is
    /// rebuilt from the factory registered under its kind in
    /// [`WorldGenerators`](crate::world::generator::WorldGenerators).
    pub fn set_generator(&mut self, generator: Option<Arc<dyn WorldGenerator>>) -> Result<()> {
        self.check_open()?;
        let old: Vec<_> = self
            .settings
            .keys()
            .filter(|key| *key == keys::GENERATOR || key.starts_with(keys::GENERATOR_PARAMETER))
            .cloned()
            .collect();
        for key in old {
            self.write_setting(key, None);
        }
        if let Some(generator) = &generator {
            self.write_setting(
                keys::GENERATOR.to_owned(),
                Some(generator.kind().to_owned()),
            );
            for (name, value) in generator.parameters() {
                self.write_setting(format!("{}{name}", keys::GENERATOR_PARAMETER), Some(value));
            }
        }
        self.generator = generator;
        Ok(())
    }

    /// Names of the packs listed in the world file's manifest. A save adds
    /// the packs of the content it writes. Compare with the loaded packs to
    /// warn before a save adds packs to the world.
    pub fn manifest_packs(&self) -> impl Iterator<Item = &str> {
        self.manifest_packs.iter().map(String::as_str)
    }

    fn check_open(&self) -> Result<()> {
        if self.is_open() {
            Ok(())
        } else {
            Err(WorldFileError::NotOpen)
        }
    }

    fn write_setting(&mut self, key: String, value: Option<String>) {
        match &value {
            Some(value) => self.settings.insert(key.clone(), value.clone()),
            None => self.settings.remove(&key),
        };
        self.unsaved_settings.insert(key, value);
    }

    /// Whether the world has opened and has not started closing.
    pub fn is_open(&self) -> bool {
        matches!(self.open_state, OpenState::Ready(_))
    }

    /// Returns the next completed operation, if any.
    pub fn poll(&mut self) -> Option<WorldFileEvent> {
        while let Some(event) = self.events.pop_front() {
            if let WorldFileEvent::Loaded(id, _) = &event
                && self.silent.remove(id)
            {
                continue;
            }
            if self.take_streamed(&event) {
                continue;
            }
            return Some(event);
        }
        None
    }

    /// Forgets a streamed request once it completes, and logs it if it
    /// failed. Returns whether the event belonged to chunk streaming.
    fn take_streamed(&mut self, event: &WorldFileEvent) -> bool {
        match event {
            WorldFileEvent::Loaded(id, result) if self.streamed.remove(id) => {
                match result {
                    // Something else loaded the chunk first.
                    Ok(_) | Err(WorldFileError::AlreadyLoaded(_)) => {}
                    Err(error) => warn!("Chunk streaming could not load a chunk: {error}"),
                }
                true
            }
            WorldFileEvent::Unloaded(id, result) if self.streamed.remove(id) => {
                match result {
                    // Something else unloaded the chunk first.
                    Ok(()) | Err(WorldFileError::MissingChunk(_)) => {}
                    Err(error) => warn!("Chunk streaming could not unload a chunk: {error}"),
                }
                true
            }
            _ => false,
        }
    }

    /// Removes the results of streamed requests from the event queue, so they
    /// do not pile up when nothing polls the file. Other events keep their
    /// order.
    fn drain_streamed(&mut self) {
        if self.streamed.is_empty() {
            return;
        }
        let mut events = std::mem::take(&mut self.events);
        events.retain(|event| !self.take_streamed(event));
        self.events = events;
    }

    /// Whether a load or [`Self::request_chunk`] for this chunk is queued or
    /// in flight.
    pub fn is_chunk_pending(&self, pos: ChunkPos) -> bool {
        self.requests.iter().any(
            |(_, request)| matches!(request, Request::Load(p) | Request::Chunk(p) if *p == pos),
        ) || self.loading.values().any(|p| *p == pos)
            || self.generating.values().any(|(p, _)| *p == pos)
            || self
                .awaiting_assets
                .iter()
                .any(|(_, batch)| batch.chunk.pos == pos)
    }

    /// The air block, set on the first update when the options named none.
    fn air(&self) -> &Handle<Block> {
        self.air
            .as_ref()
            .expect("the SQLite runtime sets the air block before using it")
    }

    fn request(&mut self, request: Request) -> RequestId {
        let id = self.next_request_id();
        self.requests.push_back((id, request));
        id
    }

    fn next_request_id(&mut self) -> RequestId {
        let id = RequestId(self.next_id);
        self.next_id = self
            .next_id
            .checked_add(1)
            .expect("too many SQLite world requests");
        id
    }
}

/// Edit queues on a world with a file load the chunks their edits need, and
/// create missing ones within `bones3.lock-chunks` and
/// `bones3.max-world-size`. Their results are not reported by
/// [`SqliteWorld::poll`].
impl ChunkSource for SqliteWorld {
    fn can_provide(&self, pos: ChunkPos) -> bool {
        self.is_open()
            && (self.contains_chunk(pos)
                || (!self.lock_chunks && self.bounds.is_none_or(|bounds| bounds.contains(pos))))
    }

    fn request(&mut self, pos: ChunkPos) {
        let id = self.request_chunk(pos);
        self.silent.insert(id);
    }

    fn is_pending(&self, pos: ChunkPos) -> bool {
        self.is_chunk_pending(pos)
    }
}

fn setting_error(key: &str, message: impl Into<String>) -> WorldFileError {
    WorldFileError::Setting {
        key: key.to_owned(),
        message: message.into(),
    }
}

fn parse_lock(value: &str) -> Result<bool> {
    match value.trim() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(setting_error(keys::LOCK_CHUNKS, "expected true or false")),
    }
}

fn parse_bounds(value: &str) -> Result<Option<WorldBounds>> {
    WorldBounds::parse_setting(value)
        .map_err(|error| setting_error(keys::MAX_WORLD_SIZE, error.to_string()))
}

/// Copies a SQLite world to a writable path, including committed WAL data.
/// Call this before opening the destination.
pub fn copy_world(source: impl AsRef<Path>, destination: impl AsRef<Path>) -> Result<()> {
    storage::copy_world(source.as_ref(), destination.as_ref())
}
