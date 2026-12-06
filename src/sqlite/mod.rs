//! Asynchronous persistence for editable SQLite worlds.

mod runtime;
mod storage;

use std::collections::{HashMap, HashSet, VecDeque};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use bevy::prelude::*;
use crossbeam_channel::{Receiver, Sender, unbounded};

use self::storage::{ActorRow, LoadBatch, Manifest, SaveBatch, Storage};
use crate::actor::ActorUuid;
use crate::block::asset::Block;
use crate::common::{ContentId, ContentIdError};
use crate::world::pack::Pack;
use crate::world::pos::{BlockPos, ChunkPos};

type Result<T> = std::result::Result<T, WorldFileError>;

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
            .add_observer(runtime::record_deletion);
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
    Loaded(RequestId, Result<Entity>),
    Unloaded(RequestId, Result<()>),
    /// The world closed. On success, every chunk and actor of the world has
    /// been unloaded and the file is no longer open.
    Closed(RequestId, Result<()>),
    /// The actor's footprint could not be restored when its chunks loaded.
    FixedActorFailed(RequestId, WorldFileError),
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
    awaiting_assets: Vec<(RequestId, LoadBatch)>,
    awaiting_footprint: Vec<runtime::PendingFixed>,
    live_actors: HashMap<Entity, runtime::LiveActor>,
    fixed_rows: HashMap<ActorUuid, ActorRow>,
    saved_actor_chunks: HashMap<ActorUuid, ChunkPos>,
    pending_deletes: HashSet<ActorUuid>,
    pending_chunk_deletes: HashSet<ChunkPos>,
    chunk_index: HashSet<ChunkPos>,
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
    Close,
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
}

struct ReadJob(RequestId, ChunkPos, Arc<HashSet<ContentId>>);

enum Reply {
    Opened(Result<(Manifest, Vec<ChunkPos>)>),
    /// The worker threads stopped and closed their connections.
    Closed,
    Saved(RequestId, Result<()>),
    Loaded(RequestId, Result<LoadBatch>),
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
                    let manifest = match storage
                        .manifest()
                        .and_then(|manifest| Ok((manifest, storage.chunk_positions()?)))
                    {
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
            awaiting_assets: Vec::new(),
            awaiting_footprint: Vec::new(),
            live_actors: HashMap::new(),
            fixed_rows: HashMap::new(),
            saved_actor_chunks: HashMap::new(),
            pending_deletes: HashSet::new(),
            pending_chunk_deletes: HashSet::new(),
            chunk_index: HashSet::new(),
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

    /// Queues loading a chunk and the actors anchored in it.
    pub fn load(&mut self, chunk: ChunkPos) -> RequestId {
        self.request(Request::Load(chunk))
    }

    /// Unloads a chunk and its actors while keeping their saved rows.
    ///
    /// Use this method to unload chunks of the open world. Despawning a
    /// chunk directly also despawns its child actors and fixed actors whose
    /// footprints touch it. SQLite treats those actors as deleted and
    /// removes their saved rows.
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

    /// Whether the world has opened and has not started closing.
    pub fn is_open(&self) -> bool {
        matches!(self.open_state, OpenState::Ready(_))
    }

    /// Returns the next completed operation, if any.
    pub fn poll(&mut self) -> Option<WorldFileEvent> {
        self.events.pop_front()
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

/// Copies a SQLite world to a writable path, including committed WAL data.
/// Call this before opening the destination.
pub fn copy_world(source: impl AsRef<Path>, destination: impl AsRef<Path>) -> Result<()> {
    storage::copy_world(source.as_ref(), destination.as_ref())
}
