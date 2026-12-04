//! Asynchronous persistence for editable SQLite worlds.

mod runtime;
mod storage;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::thread;

use bevy::prelude::*;
use crossbeam_channel::{Receiver, Sender, unbounded};

use crate::block::asset::Block;
use crate::common::{ContentId, ContentIdError};
use crate::world::pos::{BlockPos, ChunkPos};

use self::storage::{LoadBatch, SaveBatch, Storage};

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
    #[error("world needs pack {0:?}, which is not loaded")]
    MissingPack(String),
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
    #[error("load the remaining chunks in the fixed actor footprint before saving {0}")]
    PendingFootprint(ChunkPos),
    #[error("the SQLite worker disconnected")]
    Disconnected,
}

/// Installs the ECS side of the asynchronous SQLite API.
pub struct SqliteWorldPlugin;

impl Plugin for SqliteWorldPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Last, runtime::update);
    }
}

/// Identifies a queued save or load operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequestId(u64);

/// Result of an operation requested through the world file resource.
#[derive(Debug)]
pub enum WorldFileEvent {
    Opened(Result<()>),
    Saved(RequestId, Result<()>),
    Loaded(RequestId, Result<Entity>),
    /// The actor's footprint could not be restored when its chunks loaded.
    FixedActorFailed(RequestId, WorldFileError),
}

/// Connects one world entity to a SQLite file. Keep required pack handles alive
/// and poll results from this resource.
#[derive(Resource)]
pub struct SqliteWorld {
    world: Entity,
    air: Handle<Block>,
    jobs: Sender<Job>,
    replies: Receiver<Reply>,
    next_id: u64,
    requests: VecDeque<(RequestId, Request)>,
    events: VecDeque<WorldFileEvent>,
    awaiting_assets: Vec<(RequestId, LoadBatch)>,
    awaiting_footprint: Vec<runtime::PendingFixed>,
}

enum Request {
    Save(Vec<ChunkPos>),
    Load(ChunkPos),
}

enum Job {
    Save(RequestId, SaveBatch),
    Load(RequestId, ChunkPos),
}

enum Reply {
    Opened(Result<()>),
    Saved(RequestId, Result<()>),
    Loaded(RequestId, Result<LoadBatch>),
}

impl SqliteWorld {
    /// Opens or creates a world on a worker thread. The air block is used
    /// when saving one-cell markers placed directly into a chunk.
    pub fn open(path: impl Into<PathBuf>, world: Entity, air: Handle<Block>) -> Result<Self> {
        let (jobs, input) = unbounded();
        let (output, replies) = unbounded();
        let path = path.into();
        thread::Builder::new()
            .name("bones-cubed-sqlite".into())
            .spawn(move || {
                let mut storage = match Storage::open(&path) {
                    Ok(storage) => storage,
                    Err(error) => {
                        let _ = output.send(Reply::Opened(Err(error)));
                        return;
                    }
                };
                if output.send(Reply::Opened(Ok(()))).is_err() {
                    return;
                }
                while let Ok(job) = input.recv() {
                    let reply = match job {
                        Job::Save(id, batch) => Reply::Saved(id, storage.save(batch)),
                        Job::Load(id, pos) => Reply::Loaded(id, storage.load(pos)),
                    };
                    if output.send(reply).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            world,
            air,
            jobs,
            replies,
            next_id: 0,
            requests: VecDeque::new(),
            events: VecDeque::new(),
            awaiting_assets: Vec::new(),
            awaiting_footprint: Vec::new(),
        })
    }

    /// Queues a transaction for the requested chunks and their actors.
    pub fn save(&mut self, chunks: impl IntoIterator<Item = ChunkPos>) -> RequestId {
        self.request(Request::Save(chunks.into_iter().collect()))
    }

    /// Queues loading a chunk and the actors anchored in it.
    pub fn load(&mut self, chunk: ChunkPos) -> RequestId {
        self.request(Request::Load(chunk))
    }

    /// Returns the next completed operation, if any.
    pub fn poll(&mut self) -> Option<WorldFileEvent> {
        self.events.pop_front()
    }

    fn request(&mut self, request: Request) -> RequestId {
        let id = RequestId(self.next_id);
        self.next_id = self
            .next_id
            .checked_add(1)
            .expect("too many SQLite world requests");
        self.requests.push_back((id, request));
        id
    }
}

/// Copies a SQLite world to a writable path, including committed WAL data.
/// Call this before opening the destination.
pub fn copy_world(source: impl AsRef<Path>, destination: impl AsRef<Path>) -> Result<()> {
    storage::copy_world(source.as_ref(), destination.as_ref())
}
