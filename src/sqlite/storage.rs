use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use bevy::math::Vec3;
use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, Transaction, params};
use semver::Version;

use super::WorldFileError;
use crate::common::{ContentId, ContentKind};
use crate::world::fixed_actor::FixedActorRotation;
use crate::world::logical_pos::LogicalPos;
use crate::world::pos::{BlockPos, ChunkPos};

type Result<T> = std::result::Result<T, WorldFileError>;

pub(super) const VERSION: i64 = 8;
const CELL_COUNT: usize = 4096;
const SCHEMA: &str = "
    CREATE TABLE meta (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        format_version INTEGER NOT NULL
    );
    INSERT INTO meta VALUES (1, 8);
    CREATE TABLE block_types (
        id INTEGER PRIMARY KEY,
        content_id TEXT NOT NULL UNIQUE
    );
";

/// The chunk, actor and chunk data tables of version 8.
///
/// `chunks.id` and `actors.chunk` are the [`chunk_key`] of the chunk
/// position. Both tables are rowid tables: chunks are clustered in Z-order,
/// so nearby chunks share B-tree pages, and new actor rows are appended
/// instead of being scattered by their random UUIDs.
const CHUNK_SCHEMA: &str = "
    CREATE TABLE chunks (
        id INTEGER PRIMARY KEY,
        palette BLOB NOT NULL, indices BLOB NOT NULL, block_states BLOB NOT NULL DEFAULT X'',
        compositions BLOB NOT NULL DEFAULT X''
    );
    CREATE TABLE actors (
        uuid BLOB NOT NULL UNIQUE CHECK (length(uuid) = 16),
        content_id TEXT NOT NULL,
        chunk INTEGER NOT NULL,
        transform BLOB NOT NULL CHECK (length(transform) = 40),
        anchor_x INTEGER, anchor_y INTEGER, anchor_z INTEGER, replacement TEXT,
        state TEXT NOT NULL CHECK (json_valid(state) AND json_type(state) = 'object'),
        fixed_turn INTEGER NOT NULL DEFAULT 0 CHECK (fixed_turn BETWEEN 0 AND 3),
        logical_x INTEGER, logical_y INTEGER, logical_z INTEGER,
        CHECK (
            (anchor_x IS NULL AND anchor_y IS NULL AND anchor_z IS NULL AND replacement IS NULL)
            OR
            (anchor_x IS NOT NULL AND anchor_y IS NOT NULL AND anchor_z IS NOT NULL AND replacement IS NOT NULL)
        ),
        CHECK (
            (logical_x IS NULL AND logical_y IS NULL AND logical_z IS NULL)
            OR
            (logical_x IS NOT NULL AND logical_y IS NOT NULL AND logical_z IS NOT NULL)
        )
    );
    CREATE INDEX actors_by_chunk ON actors (chunk);
    CREATE TABLE chunk_data (
        chunk INTEGER NOT NULL REFERENCES chunks(id) ON DELETE CASCADE,
        key TEXT NOT NULL,
        value BLOB NOT NULL,
        UNIQUE (chunk, key)
    );
";

const SETTINGS_SCHEMA: &str = "
    CREATE TABLE world_settings (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    ) WITHOUT ROWID;
";

const MANIFEST_SCHEMA: &str = "
    CREATE TABLE pack_manifest (
        name TEXT PRIMARY KEY,
        version TEXT
    ) WITHOUT ROWID;
    CREATE TABLE content_manifest (
        pack TEXT NOT NULL REFERENCES pack_manifest(name),
        content_id TEXT NOT NULL,
        PRIMARY KEY (pack, content_id)
    ) WITHOUT ROWID;
";

/// The statements that create a new world file's tables.
#[cfg(feature = "sqlite-raw")]
pub(super) fn schema() -> String {
    [SCHEMA, CHUNK_SCHEMA, MANIFEST_SCHEMA, SETTINGS_SCHEMA].concat()
}

const CHUNK_ACTORS: &str = "
    SELECT uuid, content_id, transform, anchor_x, anchor_y, anchor_z, replacement, state, fixed_turn,
           logical_x, logical_y, logical_z
    FROM actors INDEXED BY actors_by_chunk
    WHERE chunk = ?1
";
const WRITE_ACTOR: &str = "
    INSERT INTO actors (
        uuid, content_id, chunk, transform, anchor_x, anchor_y, anchor_z, replacement, state,
        fixed_turn, logical_x, logical_y, logical_z
    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
    ON CONFLICT(uuid) DO UPDATE SET
        content_id = excluded.content_id,
        chunk = excluded.chunk,
        transform = excluded.transform,
        anchor_x = excluded.anchor_x, anchor_y = excluded.anchor_y, anchor_z = excluded.anchor_z,
        replacement = excluded.replacement, state = excluded.state, fixed_turn = excluded.fixed_turn,
        logical_x = excluded.logical_x, logical_y = excluded.logical_y, logical_z = excluded.logical_z
    WHERE (actors.content_id, actors.chunk, actors.transform,
           actors.anchor_x, actors.anchor_y, actors.anchor_z, actors.replacement, actors.state, actors.fixed_turn,
           actors.logical_x, actors.logical_y, actors.logical_z)
       IS NOT
          (excluded.content_id, excluded.chunk, excluded.transform,
           excluded.anchor_x, excluded.anchor_y, excluded.anchor_z, excluded.replacement, excluded.state, excluded.fixed_turn,
           excluded.logical_x, excluded.logical_y, excluded.logical_z)
";

pub(super) struct Storage(Connection);

pub(super) type Manifest = BTreeMap<String, ManifestPack>;

#[derive(Default)]
pub(super) struct ManifestPack {
    pub version: Option<Version>,
    pub content: Vec<ContentId>,
}

pub(super) struct SaveBatch {
    pub chunks: Vec<ChunkRow>,
    pub actors: Vec<ActorRow>,
    pub deleted_actors: Vec<[u8; 16]>,
    /// Chunks to delete with the actor rows saved in them.
    pub deleted_chunks: Vec<ChunkPos>,
    /// Actor rows that survive a chunk deletion because the actor is still
    /// live in another chunk.
    pub kept_actors: HashSet<[u8; 16]>,
    pub manifest: Manifest,
    /// Settings to write, or to remove when the value is `None`.
    pub settings: Settings,
}

/// World settings by key, in key order.
pub(super) type Settings = BTreeMap<String, Option<String>>;

pub(super) struct ChunkRow {
    pub pos: ChunkPos,
    pub palette: Vec<(ContentId, u16)>,
    pub cells: Vec<u16>,
    /// The chunk's compositions, in order, as palette indices.
    pub compositions: Vec<Vec<u16>>,
    /// The chunk's custom data. Saving replaces all of it.
    pub data: BTreeMap<String, Vec<u8>>,
}

#[derive(Clone)]
pub(super) struct ActorRow {
    pub uuid: [u8; 16],
    pub id: ContentId,
    pub chunk: ChunkPos,
    pub pose: [f32; 10],
    pub anchor: Option<(BlockPos, ContentId)>,
    /// The logical position of a dynamic actor. `None` for a fixed actor,
    /// whose logical position is its anchor.
    pub logical: Option<BlockPos>,
    pub fixed_rotation: FixedActorRotation,
    pub state: serde_json::Map<String, serde_json::Value>,
}

pub(super) struct LoadBatch {
    pub deleted_actors: Vec<([u8; 16], ContentId)>,
    pub chunk: ChunkRow,
    pub actors: Vec<ActorRow>,
}

impl Storage {
    pub fn open(path: &Path, create: bool) -> Result<Self> {
        let mut flags = OpenFlags::default();
        flags.set(OpenFlags::SQLITE_OPEN_CREATE, create);
        let mut connection = Connection::open_with_flags(path, flags)?;
        configure(&connection)?;
        // Keep the default explicitly: `FULL` would move pages on every
        // delete, and `INCREMENTAL` leaves free pages behind anyway. This
        // only applies before the first table is created.
        connection.pragma_update(None, "auto_vacuum", "NONE")?;
        if !create {
            let version = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
            check_existing_version(version)?;
        }
        let journal: String =
            connection.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        if journal != "wal" {
            return Err(WorldFileError::Invalid("SQLite could not enable WAL"));
        }
        let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        match version {
            0 if create => {
                let populated: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%')",
                    [],
                    |row| row.get(0),
                )?;
                if populated {
                    return Err(WorldFileError::Version(version));
                }
                tx.execute_batch(SCHEMA)?;
                tx.execute_batch(CHUNK_SCHEMA)?;
                tx.execute_batch(MANIFEST_SCHEMA)?;
                tx.execute_batch(SETTINGS_SCHEMA)?;
                tx.pragma_update(None, "user_version", VERSION)?;
            }
            1 ..= VERSION => {
                let meta_version: i64 =
                    tx.query_row("SELECT format_version FROM meta WHERE id = 1", [], |row| {
                        row.get(0)
                    })?;
                if meta_version != version {
                    return Err(WorldFileError::Version(meta_version));
                }
                if version == 1 {
                    migrate_manifest(&tx)?;
                }
                if version <= 2 {
                    migrate_settings(&tx)?;
                }
                if version <= 3 {
                    migrate_block_states(&tx)?;
                }
                if version <= 4 {
                    migrate_fixed_rotation(&tx)?;
                }
                if version <= 5 {
                    migrate_compositions(&tx)?;
                }
                if version <= 6 {
                    migrate_logical_pos(&tx)?;
                }
                if version <= 7 {
                    migrate_rowid_tables(&tx)?;
                }
            }
            _ => return Err(WorldFileError::Version(version)),
        }
        tx.commit()?;
        Ok(Self(connection))
    }

    pub fn open_reader(path: &Path) -> Result<Self> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        configure(&connection)?;
        Ok(Self(connection))
    }

    pub fn chunk_positions(&self) -> Result<Vec<ChunkPos>> {
        let mut statement = self.0.prepare("SELECT id FROM chunks")?;
        let mut positions = statement
            .query_map([], |row| row.get(0))?
            .map(|key| chunk_from_key(key?).ok_or(WorldFileError::Invalid("invalid chunk key")))
            .collect::<Result<Vec<_>>>()?;
        positions.sort_by_key(|pos| pos.to_array());
        Ok(positions)
    }

    pub fn save(&mut self, batch: SaveBatch) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        write_manifest(&tx, batch.manifest)?;
        for (key, value) in batch.settings {
            match value {
                Some(value) => tx.execute(
                    "INSERT INTO world_settings VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![key, value],
                )?,
                None => tx.execute("DELETE FROM world_settings WHERE key = ?1", [key])?,
            };
        }
        for pos in batch.deleted_chunks {
            delete_chunk(&tx, pos, &batch.kept_actors)?;
        }
        for chunk in &batch.chunks {
            write_chunk(&tx, chunk)?;
        }
        for uuid in batch.deleted_actors {
            tx.execute("DELETE FROM actors WHERE uuid = ?1", [uuid])?;
        }
        for actor in batch.actors {
            write_actor(&tx, actor)?;
        }
        tx.commit()?;
        Ok(())
    }

    #[cfg(feature = "sqlite-raw")]
    pub fn execute_raw(&mut self, job: super::raw::RawJob) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        job.run(&tx)?;
        tx.commit()?;
        Ok(())
    }

    pub fn settings(&self) -> Result<BTreeMap<String, String>> {
        let mut statement = self.0.prepare("SELECT key, value FROM world_settings")?;
        Ok(statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn manifest(&self) -> Result<Manifest> {
        let mut manifest = Manifest::new();
        let mut packs = self
            .0
            .prepare("SELECT name, version FROM pack_manifest ORDER BY name")?;
        let mut rows = packs.query([])?;
        while let Some(row) = rows.next()? {
            let version = row
                .get::<_, Option<String>>(1)?
                .map(|value| Version::parse(&value))
                .transpose()?;
            manifest.insert(
                row.get(0)?,
                ManifestPack {
                    version,
                    content: Vec::new(),
                },
            );
        }
        let mut content = self
            .0
            .prepare("SELECT pack, content_id FROM content_manifest ORDER BY pack, content_id")?;
        let mut rows = content.query([])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            let id = manifest_content_id(row.get(1)?)?;
            let pack = manifest
                .get_mut(&name)
                .filter(|_| id.pack() == name)
                .ok_or(WorldFileError::Invalid("invalid pack for manifest content"))?;
            pack.content.push(id);
        }
        Ok(manifest)
    }

    pub fn load(
        &mut self,
        pos: ChunkPos,
        force_missing: &HashSet<ContentId>,
        delete_missing: bool,
    ) -> Result<LoadBatch> {
        let behavior = if delete_missing {
            rusqlite::TransactionBehavior::Immediate
        } else {
            rusqlite::TransactionBehavior::Deferred
        };
        let tx = self.0.transaction_with_behavior(behavior)?;
        let key = chunk_key(pos).ok_or(WorldFileError::MissingChunk(pos))?;
        let (palette, data, states, compositions): (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) = tx
            .query_row(
                "SELECT palette, indices, block_states, compositions FROM chunks WHERE id = ?1",
                [key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?
            .ok_or(WorldFileError::MissingChunk(pos))?;
        let palette = read_palette(&tx, &palette, &states)?;
        let cells = read_cells(&data, palette.len())?;
        let compositions = read_compositions(&compositions, palette.len())?;
        let data = {
            let mut statement =
                tx.prepare_cached("SELECT key, value FROM chunk_data WHERE chunk = ?1")?;
            statement
                .query_map([key], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        let mut actors = Vec::new();
        let mut deleted_actors = Vec::new();
        {
            let mut statement = tx.prepare_cached(CHUNK_ACTORS)?;
            let mut rows = statement.query([key])?;
            while let Some(row) = rows.next()? {
                let actor = read_actor(row, pos)?;
                if force_missing.contains(&actor.id) {
                    deleted_actors.push((actor.uuid, actor.id));
                } else {
                    actors.push(actor);
                }
            }
        }
        if delete_missing {
            for (uuid, _) in &deleted_actors {
                tx.execute("DELETE FROM actors WHERE uuid = ?1", [uuid])?;
            }
        }
        tx.commit()?;
        Ok(LoadBatch {
            deleted_actors,
            chunk: ChunkRow {
                pos,
                palette,
                cells,
                compositions,
                data,
            },
            actors,
        })
    }
}

fn delete_chunk(tx: &Transaction<'_>, pos: ChunkPos, kept: &HashSet<[u8; 16]>) -> Result<()> {
    let Some(key) = chunk_key(pos) else {
        return Ok(());
    };
    // Its chunk data rows are deleted by the foreign key.
    tx.execute("DELETE FROM chunks WHERE id = ?1", [key])?;
    let uuids: Vec<[u8; 16]> = {
        let mut statement = tx.prepare_cached(
            "SELECT uuid FROM actors INDEXED BY actors_by_chunk WHERE chunk = ?1",
        )?;
        statement
            .query_map([key], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    for uuid in uuids.iter().filter(|uuid| !kept.contains(*uuid)) {
        tx.execute("DELETE FROM actors WHERE uuid = ?1", [uuid])?;
    }
    Ok(())
}

fn check_existing_version(version: i64) -> Result<()> {
    match version {
        1 ..= VERSION => Ok(()),
        _ => Err(WorldFileError::Version(version)),
    }
}

fn migrate_manifest(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(MANIFEST_SCHEMA)?;
    let names: String =
        tx.query_row("SELECT required_packs FROM meta WHERE id = 1", [], |row| {
            row.get(0)
        })?;
    let names: BTreeSet<String> = serde_json::from_str(&names)?;
    let mut manifest: Manifest = names
        .into_iter()
        .map(|name| (name, ManifestPack::default()))
        .collect();
    let mut statement = tx.prepare(
        "SELECT content_id FROM block_types
         UNION SELECT content_id FROM actors
         UNION SELECT replacement FROM actors WHERE replacement IS NOT NULL",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let id = manifest_content_id(row.get(0)?)?;
        manifest
            .entry(id.pack().to_owned())
            .or_default()
            .content
            .push(id);
    }
    drop(rows);
    drop(statement);
    write_manifest(tx, manifest)?;
    tx.execute_batch(
        "ALTER TABLE meta DROP COLUMN required_packs; UPDATE meta SET format_version = 2;",
    )?;
    tx.pragma_update(None, "user_version", 2)?;
    Ok(())
}

/// Version 3 adds the `world_settings` table.
fn migrate_settings(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(SETTINGS_SCHEMA)?;
    tx.execute_batch("UPDATE meta SET format_version = 3;")?;
    tx.pragma_update(None, "user_version", 3)?;
    Ok(())
}

fn migrate_block_states(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "ALTER TABLE chunks ADD COLUMN block_states BLOB NOT NULL DEFAULT X'';
         UPDATE meta SET format_version = 4;",
    )?;
    tx.pragma_update(None, "user_version", 4)?;
    Ok(())
}

/// Version 5 stores the fixed actor's placed orientation.
fn migrate_fixed_rotation(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "ALTER TABLE actors ADD COLUMN fixed_turn INTEGER NOT NULL DEFAULT 0
         CHECK (fixed_turn BETWEEN 0 AND 3);
         UPDATE meta SET format_version = 5;",
    )?;
    tx.pragma_update(None, "user_version", 5)?;
    Ok(())
}

/// Version 6 adds each chunk's list of compositions.
fn migrate_compositions(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "ALTER TABLE chunks ADD COLUMN compositions BLOB NOT NULL DEFAULT X'';
         UPDATE meta SET format_version = 6;",
    )?;
    tx.pragma_update(None, "user_version", 6)?;
    Ok(())
}

/// Version 7 stores the logical position of dynamic actors. Rows saved
/// earlier have none, and use the block that contains their transform.
fn migrate_logical_pos(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "ALTER TABLE actors ADD COLUMN logical_x INTEGER;
         ALTER TABLE actors ADD COLUMN logical_y INTEGER;
         ALTER TABLE actors ADD COLUMN logical_z INTEGER;
         UPDATE meta SET format_version = 7;",
    )?;
    tx.pragma_update(None, "user_version", 7)?;
    Ok(())
}

/// Version 8 rebuilds `chunks` and `actors` as rowid tables keyed by the
/// Z-order [`chunk_key`], and adds `chunk_data`.
fn migrate_rowid_tables(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "DROP INDEX actors_by_chunk;
         ALTER TABLE chunks RENAME TO chunks_v7;
         ALTER TABLE actors RENAME TO actors_v7;",
    )?;
    tx.execute_batch(CHUNK_SCHEMA)?;
    let out_of_range = || WorldFileError::Invalid("chunk position is outside the storable range");
    {
        let mut read = tx.prepare(
            "SELECT x, y, z, palette, indices, block_states, compositions FROM chunks_v7",
        )?;
        let mut write = tx.prepare(
            "INSERT INTO chunks (id, palette, indices, block_states, compositions)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        let mut rows = read.query([])?;
        while let Some(row) = rows.next()? {
            let pos = ChunkPos::new(row.get(0)?, row.get(1)?, row.get(2)?);
            let key = chunk_key(pos).ok_or_else(out_of_range)?;
            write.execute(params![
                key,
                row.get::<_, Value>(3)?,
                row.get::<_, Value>(4)?,
                row.get::<_, Value>(5)?,
                row.get::<_, Value>(6)?
            ])?;
        }
    }
    {
        // Rows are copied chunk by chunk, so each chunk's actors start out
        // next to each other.
        let mut read = tx.prepare(
            "SELECT uuid, content_id, chunk_x, chunk_y, chunk_z, transform, anchor_x, anchor_y,
                    anchor_z, replacement, state, fixed_turn, logical_x, logical_y, logical_z
             FROM actors_v7 ORDER BY chunk_x, chunk_y, chunk_z",
        )?;
        let mut write = tx.prepare(
            "INSERT INTO actors (
                 uuid, content_id, chunk, transform, anchor_x, anchor_y, anchor_z, replacement,
                 state, fixed_turn, logical_x, logical_y, logical_z
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        )?;
        let mut rows = read.query([])?;
        while let Some(row) = rows.next()? {
            let pos = ChunkPos::new(row.get(2)?, row.get(3)?, row.get(4)?);
            let key = chunk_key(pos).ok_or_else(out_of_range)?;
            write.execute(params![
                row.get::<_, Value>(0)?,
                row.get::<_, Value>(1)?,
                key,
                row.get::<_, Value>(5)?,
                row.get::<_, Value>(6)?,
                row.get::<_, Value>(7)?,
                row.get::<_, Value>(8)?,
                row.get::<_, Value>(9)?,
                row.get::<_, Value>(10)?,
                row.get::<_, Value>(11)?,
                row.get::<_, Value>(12)?,
                row.get::<_, Value>(13)?,
                row.get::<_, Value>(14)?,
            ])?;
        }
    }
    tx.execute_batch(
        "DROP TABLE chunks_v7;
         DROP TABLE actors_v7;
         UPDATE meta SET format_version = 8;",
    )?;
    tx.pragma_update(None, "user_version", VERSION)?;
    Ok(())
}

/// Sets the options every connection to a world file uses.
///
/// - `foreign_keys` is per connection and off by default, so it must be set for
///   the manifest and chunk data references to be enforced.
/// - `synchronous = NORMAL` is the recommended setting for WAL: commits stay
///   atomic and durable across application crashes, and only checkpoints wait
///   for `fsync`.
fn configure(connection: &Connection) -> Result<()> {
    connection.pragma_update(None, "foreign_keys", true)?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    Ok(())
}

/// The lowest chunk coordinate a world file can store on each axis.
pub const MIN_CHUNK_COORD: i32 = -(1 << 20);
/// The highest chunk coordinate a world file can store on each axis.
pub const MAX_CHUNK_COORD: i32 = (1 << 20) - 1;

/// The key of a chunk position in a world file's `chunks.id`,
/// `actors.chunk` and `chunk_data.chunk` columns, or `None` if the
/// position is outside [`MIN_CHUNK_COORD`] to [`MAX_CHUNK_COORD`] on any
/// axis.
///
/// Each axis is offset by 2^20 to 21 unsigned bits, which are interleaved
/// into a 63-bit Z-order (Morton) code: bit `i` of x, y and z become bits
/// `3i`, `3i + 1` and `3i + 2`. Sorting by the key keeps chunks that are
/// close in all three axes close in the file, including across zero.
pub fn chunk_key(pos: ChunkPos) -> Option<i64> {
    let axis = |value: i32| {
        (MIN_CHUNK_COORD ..= MAX_CHUNK_COORD)
            .contains(&value)
            .then(|| spread_bits((value - MIN_CHUNK_COORD) as u64))
    };
    let [x, y, z] = pos.to_array();
    Some((axis(x)? | axis(y)? << 1 | axis(z)? << 2) as i64)
}

/// The chunk position of a [`chunk_key`], or `None` if the key is negative.
pub fn chunk_from_key(key: i64) -> Option<ChunkPos> {
    let key = u64::try_from(key).ok()?;
    let axis = |shift: u32| compact_bits(key >> shift) as i32 + MIN_CHUNK_COORD;
    Some(ChunkPos::new(axis(0), axis(1), axis(2)))
}

/// Moves the low 21 bits of `value` to every third bit.
fn spread_bits(value: u64) -> u64 {
    let mut x = value & 0x1f_ffff;
    x = (x | x << 32) & 0x001f_0000_0000_ffff;
    x = (x | x << 16) & 0x001f_0000_ff00_00ff;
    x = (x | x << 8) & 0x100f_00f0_0f00_f00f;
    x = (x | x << 4) & 0x10c3_0c30_c30c_30c3;
    x = (x | x << 2) & 0x1249_2492_4924_9249;
    x
}

/// The inverse of [`spread_bits`].
fn compact_bits(value: u64) -> u64 {
    let mut x = value & 0x1249_2492_4924_9249;
    x = (x ^ x >> 2) & 0x10c3_0c30_c30c_30c3;
    x = (x ^ x >> 4) & 0x100f_00f0_0f00_f00f;
    x = (x ^ x >> 8) & 0x001f_0000_ff00_00ff;
    x = (x ^ x >> 16) & 0x001f_0000_0000_ffff;
    x = (x ^ x >> 32) & 0x1f_ffff;
    x
}

fn manifest_content_id(value: String) -> Result<ContentId> {
    let id: ContentId = value.parse()?;
    if matches!(id.kind(), ContentKind::Block | ContentKind::Actor) {
        Ok(id)
    } else {
        Err(WorldFileError::Invalid(
            "manifest content must be a block or actor",
        ))
    }
}

fn write_manifest(tx: &Transaction<'_>, manifest: Manifest) -> Result<()> {
    for (name, pack) in manifest {
        let old: Option<Option<String>> = tx
            .query_row(
                "SELECT version FROM pack_manifest WHERE name = ?1",
                [&name],
                |row| row.get(0),
            )
            .optional()?;
        let update = match (old, &pack.version) {
            (None | Some(None), _) => true,
            (Some(Some(old)), Some(new)) => new.cmp_precedence(&Version::parse(&old)?).is_gt(),
            (Some(Some(_)), None) => false,
        };
        if update {
            tx.execute(
                "INSERT INTO pack_manifest VALUES (?1, ?2)
                 ON CONFLICT(name) DO UPDATE SET version = excluded.version",
                params![name, pack.version.as_ref().map(Version::to_string)],
            )?;
        }
        for id in pack.content {
            tx.execute(
                "INSERT INTO content_manifest VALUES (?1, ?2) ON CONFLICT DO NOTHING",
                params![name, id.to_string()],
            )?;
        }
    }
    Ok(())
}

fn read_id(value: String, expected: ContentKind) -> Result<ContentId> {
    let id: ContentId = value.parse()?;
    if id.kind() != expected {
        return Err(crate::common::ContentIdError::WrongKind { id, expected }.into());
    }
    Ok(id)
}

fn write_chunk(tx: &Transaction<'_>, chunk: &ChunkRow) -> Result<()> {
    let mut palette = Vec::with_capacity(chunk.palette.len() * 8);
    for (id, _) in &chunk.palette {
        let id = id.to_string();
        tx.execute(
            "INSERT INTO block_types (content_id) VALUES (?1) ON CONFLICT DO NOTHING",
            [&id],
        )?;
        let key: i64 = tx.query_row(
            "SELECT id FROM block_types WHERE content_id = ?1",
            [&id],
            |row| row.get(0),
        )?;
        palette.extend(key.to_le_bytes());
    }
    let states: Vec<_> = if chunk.palette.iter().any(|(_, state)| *state != 0) {
        chunk
            .palette
            .iter()
            .flat_map(|(_, state)| state.to_le_bytes())
            .collect()
    } else {
        Vec::new()
    };
    let key = chunk_key(chunk.pos).ok_or(WorldFileError::OutOfBounds(chunk.pos))?;
    tx.execute(
        "INSERT INTO chunks (id, palette, indices, block_states, compositions)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(id) DO UPDATE SET
             palette = excluded.palette, indices = excluded.indices,
             block_states = excluded.block_states, compositions = excluded.compositions
         WHERE chunks.palette <> excluded.palette OR chunks.indices <> excluded.indices
             OR chunks.block_states <> excluded.block_states
             OR chunks.compositions <> excluded.compositions",
        params![
            key,
            palette,
            write_cells(&chunk.cells),
            states,
            write_compositions(&chunk.compositions)
        ],
    )?;
    write_chunk_data(tx, key, &chunk.data)
}

/// Replaces a chunk's data rows, writing only the keys that changed.
fn write_chunk_data(
    tx: &Transaction<'_>,
    chunk: i64,
    data: &BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    let removed: Vec<String> = {
        let mut statement = tx.prepare_cached("SELECT key FROM chunk_data WHERE chunk = ?1")?;
        statement
            .query_map([chunk], |row| row.get::<_, String>(0))?
            .filter(|key| key.as_ref().is_ok_and(|key| !data.contains_key(key)))
            .collect::<rusqlite::Result<_>>()?
    };
    for key in removed {
        tx.prepare_cached("DELETE FROM chunk_data WHERE chunk = ?1 AND key = ?2")?
            .execute(params![chunk, key])?;
    }
    let mut write = tx.prepare_cached(
        "INSERT INTO chunk_data (chunk, key, value) VALUES (?1, ?2, ?3)
         ON CONFLICT(chunk, key) DO UPDATE SET value = excluded.value
         WHERE chunk_data.value <> excluded.value",
    )?;
    for (key, value) in data {
        write.execute(params![chunk, key, value])?;
    }
    Ok(())
}

/// Each composition is a `u16` part count, then one `u16` palette index per
/// part, all little-endian.
fn write_compositions(compositions: &[Vec<u16>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for parts in compositions {
        bytes.extend((parts.len() as u16).to_le_bytes());
        for part in parts {
            bytes.extend(part.to_le_bytes());
        }
    }
    bytes
}

fn read_compositions(bytes: &[u8], palette_len: usize) -> Result<Vec<Vec<u16>>> {
    let invalid = || WorldFileError::Invalid("invalid chunk compositions");
    let mut values = bytes.as_chunks::<2>();
    if !values.1.is_empty() {
        return Err(invalid());
    }
    let mut compositions = Vec::new();
    while let Some((count, rest)) = values.0.split_first() {
        let count = usize::from(u16::from_le_bytes(*count));
        let (parts, rest) = rest.split_at_checked(count).ok_or_else(invalid)?;
        let parts: Vec<u16> = parts.iter().map(|&part| u16::from_le_bytes(part)).collect();
        if parts.iter().any(|&part| usize::from(part) >= palette_len) {
            return Err(invalid());
        }
        compositions.push(parts);
        values.0 = rest;
    }
    Ok(compositions)
}

fn write_cells(cells: &[u16]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for run in cells.chunk_by(|a, b| a == b) {
        bytes.extend((run.len() as u16).to_le_bytes());
        bytes.extend(run[0].to_le_bytes());
    }
    bytes
}

fn read_palette(
    tx: &Transaction<'_>,
    bytes: &[u8],
    states: &[u8],
) -> Result<Vec<(ContentId, u16)>> {
    if bytes.is_empty() || bytes.len() % 8 != 0 || bytes.len() / 8 > CELL_COUNT {
        return Err(WorldFileError::Invalid("invalid chunk palette length"));
    }
    if !states.is_empty() && states.len() != bytes.len() / 4 {
        return Err(WorldFileError::Invalid("invalid chunk block states length"));
    }
    let states = states.as_chunks::<2>().0;
    let mut block = tx.prepare_cached("SELECT content_id FROM block_types WHERE id = ?1")?;
    bytes
        .as_chunks::<8>()
        .0
        .iter()
        .enumerate()
        .map(|(index, &key)| {
            let id = block
                .query_row([i64::from_le_bytes(key)], |row| row.get::<_, String>(0))
                .optional()?
                .ok_or(WorldFileError::Invalid(
                    "chunk palette refers to an unknown block type key",
                ))?;
            let state = states.get(index).copied().map_or(0, u16::from_le_bytes);
            Ok((read_id(id, ContentKind::Block)?, state))
        })
        .collect()
}

fn read_cells(bytes: &[u8], palette_len: usize) -> Result<Vec<u16>> {
    let (runs, rem) = bytes.as_chunks::<4>();
    if !rem.is_empty() {
        return Err(WorldFileError::Invalid("invalid chunk run data"));
    }
    let mut cells = Vec::with_capacity(CELL_COUNT);
    for &[lo_count, hi_count, lo_index, hi_index] in runs {
        let count = usize::from(u16::from_le_bytes([lo_count, hi_count]));
        let index = u16::from_le_bytes([lo_index, hi_index]);
        if count == 0 || cells.len() + count > CELL_COUNT || usize::from(index) >= palette_len {
            return Err(WorldFileError::Invalid(
                "invalid chunk run or palette index",
            ));
        }
        cells.resize(cells.len() + count, index);
    }
    if cells.len() != CELL_COUNT {
        return Err(WorldFileError::Invalid("chunk does not contain 4096 cells"));
    }
    Ok(cells)
}

fn write_actor(tx: &Transaction<'_>, actor: ActorRow) -> Result<()> {
    let chunk = chunk_key(actor.chunk).ok_or(WorldFileError::OutOfBounds(actor.chunk))?;
    let pose: Vec<_> = actor.pose.into_iter().flat_map(f32::to_le_bytes).collect();
    let (ax, ay, az, replacement) = match actor.anchor {
        Some((anchor, replacement)) => (
            Some(anchor.x),
            Some(anchor.y),
            Some(anchor.z),
            Some(replacement.to_string()),
        ),
        None => (None, None, None, None),
    };
    let logical = actor.logical.map(|pos| pos.0);
    let state = serde_json::to_string(&actor.state)?;
    tx.execute(
        WRITE_ACTOR,
        params![
            actor.uuid,
            actor.id.to_string(),
            chunk,
            pose,
            ax,
            ay,
            az,
            replacement,
            state,
            actor.fixed_rotation.turns(),
            logical.map(|pos| pos.x),
            logical.map(|pos| pos.y),
            logical.map(|pos| pos.z),
        ],
    )?;
    Ok(())
}

fn read_actor(row: &Row<'_>, chunk: ChunkPos) -> Result<ActorRow> {
    let bytes: [u8; 40] = row.get(2)?;
    let pose =
        std::array::from_fn(|i| f32::from_le_bytes(bytes[i * 4 ..][.. 4].try_into().unwrap()));
    if !pose.iter().all(|n| n.is_finite()) {
        return Err(WorldFileError::Invalid(
            "actor transform contains a non-finite value",
        ));
    }
    let anchor = match row.get::<_, Option<i32>>(3)? {
        Some(x) => {
            let anchor = BlockPos::new(x, row.get(4)?, row.get(5)?);
            if anchor.chunk_pos() != chunk {
                return Err(WorldFileError::Invalid(
                    "fixed actor anchor is outside its saved chunk",
                ));
            }
            Some((anchor, read_id(row.get(6)?, ContentKind::Block)?))
        }
        None => None,
    };
    let turns: i32 = row.get(8)?;
    if !(0 ..= 3).contains(&turns) {
        return Err(WorldFileError::Invalid("invalid fixed actor orientation"));
    }
    let logical = match (&anchor, row.get::<_, Option<i32>>(9)?) {
        (Some(_), _) => None,
        (None, Some(x)) => {
            let (Some(y), Some(z)) = (row.get(10)?, row.get(11)?) else {
                return Err(WorldFileError::Invalid("incomplete actor logical position"));
            };
            Some(BlockPos::new(x, y, z))
        }
        // Saved before version 7.
        (None, None) => Some(LogicalPos::containing(Vec3::from_slice(&pose[.. 3])).0),
    };
    if logical.is_some_and(|pos| pos.chunk_pos() != chunk) {
        return Err(WorldFileError::Invalid(
            "actor logical position is outside its saved chunk",
        ));
    }
    Ok(ActorRow {
        fixed_rotation: FixedActorRotation::new(turns),
        uuid: row.get(0)?,
        id: read_id(row.get(1)?, ContentKind::Actor)?,
        chunk,
        pose,
        anchor,
        logical,
        state: serde_json::from_str(&row.get::<_, String>(7)?)?,
    })
}

pub(super) fn copy_world(source: &Path, destination: &Path) -> Result<()> {
    let source = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    source.backup(rusqlite::DatabaseName::Main, destination, None)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compositions_round_trip() {
        let compositions = vec![vec![1, 2], vec![], vec![3]];
        let bytes = write_compositions(&compositions);
        assert_eq!(read_compositions(&bytes, 4).unwrap(), compositions);
        assert!(read_compositions(&bytes, 3).is_err());
        assert!(read_compositions(&bytes[.. bytes.len() - 1], 4).is_err());
        assert!(read_compositions(&[], 1).unwrap().is_empty());
    }

    #[test]
    fn chunk_actor_lookup_uses_index() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db.execute_batch(CHUNK_SCHEMA).unwrap();
        let query = format!("EXPLAIN QUERY PLAN {CHUNK_ACTORS}");
        let plan: String = db.query_row(&query, [1], |row| row.get(3)).unwrap();
        assert!(
            plan.contains("SEARCH actors USING INDEX actors_by_chunk (chunk=?)"),
            "{plan}"
        );
    }

    #[test]
    fn chunk_lookups_use_rowid() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db.execute_batch(CHUNK_SCHEMA).unwrap();
        let plan: String = db
            .query_row(
                "EXPLAIN QUERY PLAN SELECT palette FROM chunks WHERE id = ?1",
                [1],
                |row| row.get(3),
            )
            .unwrap();
        assert!(
            plan.contains("USING INTEGER PRIMARY KEY (rowid=?)"),
            "{plan}"
        );
        let rowid_tables: i64 = db
            .query_row(
                "SELECT count(*) FROM sqlite_schema
                 WHERE name IN ('chunks', 'actors', 'chunk_data') AND sql NOT LIKE '%WITHOUT ROWID%'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rowid_tables, 3);
    }

    #[test]
    fn chunk_keys_round_trip() {
        let min = MIN_CHUNK_COORD;
        let max = MAX_CHUNK_COORD;
        for pos in [
            [0, 0, 0],
            [-1, 0, 1],
            [min, min, min],
            [max, max, max],
            [min, 0, max],
            [12_345, -67_890, 1],
        ] {
            let pos = ChunkPos::new(pos[0], pos[1], pos[2]);
            let key = chunk_key(pos).unwrap();
            assert!(key >= 0);
            assert_eq!(chunk_from_key(key), Some(pos));
        }
        assert_eq!(chunk_key(ChunkPos::new(min, min, min)), Some(0));
        assert_eq!(chunk_key(ChunkPos::new(max, max, max)), Some(i64::MAX));
        assert_eq!(chunk_key(ChunkPos::new(max + 1, 0, 0)), None);
        assert_eq!(chunk_key(ChunkPos::new(0, min - 1, 0)), None);
        assert_eq!(chunk_from_key(-1), None);
    }

    #[test]
    fn chunk_keys_interleave_axes() {
        let origin = chunk_key(ChunkPos::new(0, 0, 0)).unwrap();
        assert_eq!(chunk_key(ChunkPos::new(1, 0, 0)).unwrap() - origin, 1);
        assert_eq!(chunk_key(ChunkPos::new(0, 1, 0)).unwrap() - origin, 2);
        assert_eq!(chunk_key(ChunkPos::new(0, 0, 1)).unwrap() - origin, 4);
        // A 2x2x2 block of chunks has 8 consecutive keys, so neighbours
        // share pages.
        let mut keys: Vec<_> = (0 .. 8)
            .map(|i| chunk_key(ChunkPos::new(i & 1, i >> 1 & 1, i >> 2)).unwrap())
            .collect();
        keys.sort();
        assert_eq!(keys, (origin .. origin + 8).collect::<Vec<_>>());
    }

    fn temp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "bones-cubed-{name}-{}.sqlite",
            uuid::Uuid::new_v4()
        ))
    }

    #[test]
    fn connections_enforce_foreign_keys_and_use_normal_sync() {
        let path = temp_path("pragmas");
        let storage = Storage::open(&path, true).unwrap();
        let reader = Storage::open_reader(&path).unwrap();
        for connection in [&storage.0, &reader.0] {
            let pragma = |name: &str| -> i64 {
                connection
                    .pragma_query_value(None, name, |row| row.get(0))
                    .unwrap()
            };
            assert_eq!(pragma("foreign_keys"), 1);
            // NORMAL
            assert_eq!(pragma("synchronous"), 1);
            // NONE
            assert_eq!(pragma("auto_vacuum"), 0);
        }
        let journal: String = storage
            .0
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(journal, "wal");
        let error = storage.0.execute(
            "INSERT INTO content_manifest VALUES ('missing', 'missing:block/stone')",
            [],
        );
        assert!(error.is_err());
        let error = storage
            .0
            .execute("INSERT INTO chunk_data VALUES (1, 'fog', X'00')", []);
        assert!(error.is_err());
        drop((storage, reader));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn actor_logical_position_is_all_or_nothing() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db.execute_batch(CHUNK_SCHEMA).unwrap();
        let insert = |logical: [Option<i32>; 3]| {
            db.execute(
                "INSERT INTO actors (uuid, content_id, chunk, transform, state, logical_x, logical_y, logical_z)
                 VALUES (randomblob(16), 'a:actor/b', 0, zeroblob(40), '{}', ?1, ?2, ?3)",
                params![logical[0], logical[1], logical[2]],
            )
        };
        assert!(insert([None, None, None]).is_ok());
        assert!(insert([Some(1), Some(2), Some(3)]).is_ok());
        assert!(insert([Some(1), None, Some(3)]).is_err());
        assert!(insert([None, Some(2), None]).is_err());
    }
}
