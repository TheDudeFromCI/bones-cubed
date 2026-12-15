//! Raw SQL access to a world file, for apps that store content the
//! [`SqliteWorld`] API cannot express. Enabled by the `sqlite-raw` feature.
//!
//! [`SqliteWorld::execute_raw`] runs a closure on the world's writer
//! connection, in its own transaction, in order with the saves that were
//! queued before it. Apps can create their own tables, and read or write
//! them there; [`schema`] lists the tables Bones³ owns.
//!
//! # Rules
//!
//! - Give app tables, indexes and triggers a prefix of their own. Bones³ never
//!   touches objects it did not create, and copies them with
//!   [`copy_world`](super::copy_world).
//! - Treat Bones³ tables as read-only. Their layout changes with
//!   [`FORMAT_VERSION`], and loaded chunks and actors do not see rows changed
//!   underneath them; a later save can overwrite such changes.
//! - Rows that refer to chunks can use [`chunk_key`](super::chunk_key), the key
//!   of `chunks.id`. A foreign key to it with `ON DELETE CASCADE` deletes them
//!   with the chunk: every connection enables `foreign_keys`.
//! - The closure runs on the writer thread and blocks saves while it runs. Send
//!   results back through a channel it captures.

pub use rusqlite;

use super::{Request, RequestId, SqliteWorld};

/// The world file format version these tables belong to. Files are
/// migrated to it when they open.
pub const FORMAT_VERSION: i64 = super::storage::VERSION;

/// The `CREATE` statements of the tables Bones³ owns in a new world file.
pub fn schema() -> String {
    super::storage::schema()
}

type RawFn = Box<dyn FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<()> + Send + 'static>;

/// A queued closure. The mutex makes it `Sync`, as components must be; it
/// is only ever taken by value.
pub(super) struct RawJob(std::sync::Mutex<RawFn>);

impl RawJob {
    pub(super) fn run(self, tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
        let job = self
            .0
            .into_inner()
            .unwrap_or_else(|error| error.into_inner());
        job(tx)
    }
}

impl SqliteWorld {
    /// Queues a closure to run on the world file's writer connection, in an
    /// immediate transaction that commits if it returns `Ok`. Reported as
    /// [`WorldFileEvent::Raw`](super::WorldFileEvent::Raw) once the
    /// transaction has finished.
    ///
    /// It runs once the world has opened, after earlier requests have been
    /// sent to the writer. See the [module docs](self) for the rules.
    pub fn execute_raw(
        &mut self,
        job: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<()> + Send + 'static,
    ) -> RequestId {
        self.request(Request::Raw(RawJob(std::sync::Mutex::new(Box::new(job)))))
    }
}
