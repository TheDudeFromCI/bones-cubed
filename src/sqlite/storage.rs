use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use bevy::math::Vec3;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, Transaction, params};
use semver::Version;

use super::WorldFileError;
use crate::common::{ContentId, ContentKind};
use crate::world::fixed_actor::FixedActorRotation;
use crate::world::logical_pos::LogicalPos;
use crate::world::pos::{BlockPos, ChunkPos};

type Result<T> = std::result::Result<T, WorldFileError>;

const VERSION: i64 = 7;
const CELL_COUNT: usize = 4096;
const SCHEMA: &str = "
    CREATE TABLE meta (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        format_version INTEGER NOT NULL
    );
    INSERT INTO meta VALUES (1, 7);
    CREATE TABLE block_types (
        id INTEGER PRIMARY KEY,
        content_id TEXT NOT NULL UNIQUE
    );
    CREATE TABLE chunks (
        x INTEGER NOT NULL, y INTEGER NOT NULL, z INTEGER NOT NULL,
        palette BLOB NOT NULL, indices BLOB NOT NULL, block_states BLOB NOT NULL DEFAULT X'',
        compositions BLOB NOT NULL DEFAULT X'',
        PRIMARY KEY (x, y, z)
    ) WITHOUT ROWID;
    CREATE TABLE actors (
        uuid BLOB PRIMARY KEY CHECK (length(uuid) = 16),
        content_id TEXT NOT NULL,
        chunk_x INTEGER NOT NULL, chunk_y INTEGER NOT NULL, chunk_z INTEGER NOT NULL,
        transform BLOB NOT NULL CHECK (length(transform) = 40),
        anchor_x INTEGER, anchor_y INTEGER, anchor_z INTEGER, replacement TEXT,
        state TEXT NOT NULL CHECK (json_valid(state) AND json_type(state) = 'object'),
        fixed_turn INTEGER NOT NULL DEFAULT 0 CHECK (fixed_turn BETWEEN 0 AND 3),
        logical_x INTEGER, logical_y INTEGER, logical_z INTEGER,
        CHECK (
            (anchor_x IS NULL AND anchor_y IS NULL AND anchor_z IS NULL AND replacement IS NULL)
            OR
            (anchor_x IS NOT NULL AND anchor_y IS NOT NULL AND anchor_z IS NOT NULL AND replacement IS NOT NULL)
        )
    ) WITHOUT ROWID;
    CREATE INDEX actors_by_chunk ON actors (chunk_x, chunk_y, chunk_z);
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

const CHUNK_ACTORS: &str = "
    SELECT uuid, content_id, transform, anchor_x, anchor_y, anchor_z, replacement, state, fixed_turn,
           logical_x, logical_y, logical_z
    FROM actors INDEXED BY actors_by_chunk
    WHERE chunk_x = ?1 AND chunk_y = ?2 AND chunk_z = ?3
";
const WRITE_ACTOR: &str = "
    INSERT INTO actors VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
    ON CONFLICT(uuid) DO UPDATE SET
        content_id = excluded.content_id,
        chunk_x = excluded.chunk_x, chunk_y = excluded.chunk_y, chunk_z = excluded.chunk_z,
        transform = excluded.transform,
        anchor_x = excluded.anchor_x, anchor_y = excluded.anchor_y, anchor_z = excluded.anchor_z,
        replacement = excluded.replacement, state = excluded.state, fixed_turn = excluded.fixed_turn,
        logical_x = excluded.logical_x, logical_y = excluded.logical_y, logical_z = excluded.logical_z
    WHERE (actors.content_id, actors.chunk_x, actors.chunk_y, actors.chunk_z, actors.transform,
           actors.anchor_x, actors.anchor_y, actors.anchor_z, actors.replacement, actors.state, actors.fixed_turn,
           actors.logical_x, actors.logical_y, actors.logical_z)
       IS NOT
          (excluded.content_id, excluded.chunk_x, excluded.chunk_y, excluded.chunk_z, excluded.transform,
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
        connection.pragma_update(None, "foreign_keys", true)?;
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
            }
            _ => return Err(WorldFileError::Version(version)),
        }
        tx.commit()?;
        Ok(Self(connection))
    }

    pub fn open_reader(path: &Path) -> Result<Self> {
        Ok(Self(Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?))
    }

    pub fn chunk_positions(&self) -> Result<Vec<ChunkPos>> {
        let mut statement = self
            .0
            .prepare("SELECT x, y, z FROM chunks ORDER BY x, y, z")?;
        Ok(statement
            .query_map([], |row| {
                Ok(ChunkPos::new(row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<rusqlite::Result<_>>()?)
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
        let [x, y, z] = pos.to_array();
        let (palette, data, states, compositions): (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) = tx
            .query_row(
                "SELECT palette, indices, block_states, compositions FROM chunks
                 WHERE x = ?1 AND y = ?2 AND z = ?3",
                [x, y, z],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?
            .ok_or(WorldFileError::MissingChunk(pos))?;
        let palette = read_palette(&tx, &palette, &states)?;
        let cells = read_cells(&data, palette.len())?;
        let compositions = read_compositions(&compositions, palette.len())?;
        let mut actors = Vec::new();
        let mut deleted_actors = Vec::new();
        {
            let mut statement = tx.prepare_cached(CHUNK_ACTORS)?;
            let mut rows = statement.query([x, y, z])?;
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
            },
            actors,
        })
    }
}

fn delete_chunk(tx: &Transaction<'_>, pos: ChunkPos, kept: &HashSet<[u8; 16]>) -> Result<()> {
    let [x, y, z] = pos.to_array();
    tx.execute(
        "DELETE FROM chunks WHERE x = ?1 AND y = ?2 AND z = ?3",
        [x, y, z],
    )?;
    let uuids: Vec<[u8; 16]> = {
        let mut statement = tx.prepare_cached(
            "SELECT uuid FROM actors INDEXED BY actors_by_chunk
             WHERE chunk_x = ?1 AND chunk_y = ?2 AND chunk_z = ?3",
        )?;
        statement
            .query_map([x, y, z], |row| row.get(0))?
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
    tx.pragma_update(None, "user_version", VERSION)?;
    Ok(())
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
    let [x, y, z] = chunk.pos.to_array();
    tx.execute(
        "INSERT INTO chunks (x, y, z, palette, indices, block_states, compositions)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(x, y, z) DO UPDATE SET
             palette = excluded.palette, indices = excluded.indices,
             block_states = excluded.block_states, compositions = excluded.compositions
         WHERE chunks.palette <> excluded.palette OR chunks.indices <> excluded.indices
             OR chunks.block_states <> excluded.block_states
             OR chunks.compositions <> excluded.compositions",
        params![
            x,
            y,
            z,
            palette,
            write_cells(&chunk.cells),
            states,
            write_compositions(&chunk.compositions)
        ],
    )?;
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
    let [x, y, z] = actor.chunk.to_array();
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
            x,
            y,
            z,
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
        let query = format!("EXPLAIN QUERY PLAN {CHUNK_ACTORS}");
        let plan: String = db.query_row(&query, [1, 2, 3], |row| row.get(3)).unwrap();
        assert!(
            plan.contains("SEARCH actors USING INDEX actors_by_chunk"),
            "{plan}"
        );
        assert!(
            plan.contains("chunk_x=? AND chunk_y=? AND chunk_z=?"),
            "{plan}"
        );
    }
}
