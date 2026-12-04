use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, Transaction, params};

use super::WorldFileError;
use crate::common::{ContentId, ContentKind};
use crate::world::pos::{BlockPos, ChunkPos};

type Result<T> = std::result::Result<T, WorldFileError>;

const VERSION: i64 = 1;
const CELL_COUNT: usize = 4096;
const SCHEMA: &str = "
    CREATE TABLE meta (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        format_version INTEGER NOT NULL,
        required_packs TEXT NOT NULL
    );
    INSERT INTO meta VALUES (1, 1, '[]');
    CREATE TABLE block_types (
        id INTEGER PRIMARY KEY,
        content_id TEXT NOT NULL UNIQUE
    );
    CREATE TABLE chunks (
        x INTEGER NOT NULL, y INTEGER NOT NULL, z INTEGER NOT NULL,
        palette BLOB NOT NULL, indices BLOB NOT NULL,
        PRIMARY KEY (x, y, z)
    ) WITHOUT ROWID;
    CREATE TABLE actors (
        uuid BLOB PRIMARY KEY CHECK (length(uuid) = 16),
        content_id TEXT NOT NULL,
        chunk_x INTEGER NOT NULL, chunk_y INTEGER NOT NULL, chunk_z INTEGER NOT NULL,
        transform BLOB NOT NULL CHECK (length(transform) = 40),
        anchor_x INTEGER, anchor_y INTEGER, anchor_z INTEGER, replacement TEXT,
        state TEXT NOT NULL CHECK (json_valid(state) AND json_type(state) = 'object'),
        CHECK (
            (anchor_x IS NULL AND anchor_y IS NULL AND anchor_z IS NULL AND replacement IS NULL)
            OR
            (anchor_x IS NOT NULL AND anchor_y IS NOT NULL AND anchor_z IS NOT NULL AND replacement IS NOT NULL)
        )
    ) WITHOUT ROWID;
    CREATE INDEX actors_by_chunk ON actors (chunk_x, chunk_y, chunk_z);
";

const CHUNK_ACTORS: &str = "
    SELECT uuid, content_id, transform, anchor_x, anchor_y, anchor_z, replacement, state
    FROM actors INDEXED BY actors_by_chunk
    WHERE chunk_x = ?1 AND chunk_y = ?2 AND chunk_z = ?3
";
const WRITE_ACTOR: &str = "
    INSERT INTO actors VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
    ON CONFLICT(uuid) DO UPDATE SET
        content_id = excluded.content_id,
        chunk_x = excluded.chunk_x, chunk_y = excluded.chunk_y, chunk_z = excluded.chunk_z,
        transform = excluded.transform,
        anchor_x = excluded.anchor_x, anchor_y = excluded.anchor_y, anchor_z = excluded.anchor_z,
        replacement = excluded.replacement, state = excluded.state
    WHERE (actors.content_id, actors.chunk_x, actors.chunk_y, actors.chunk_z, actors.transform,
           actors.anchor_x, actors.anchor_y, actors.anchor_z, actors.replacement, actors.state)
       IS NOT
          (excluded.content_id, excluded.chunk_x, excluded.chunk_y, excluded.chunk_z, excluded.transform,
           excluded.anchor_x, excluded.anchor_y, excluded.anchor_z, excluded.replacement, excluded.state)
";

pub(super) struct Storage(Connection);

pub(super) struct Catalog {
    pub packs: Vec<String>,
    blocks: HashMap<i64, ContentId>,
}

impl Catalog {
    pub fn blocks(&self) -> impl Iterator<Item = &ContentId> {
        self.blocks.values()
    }
}

pub(super) struct SaveBatch {
    pub chunks: Vec<ChunkRow>,
    pub actors: HashMap<[u8; 16], ActorCandidate>,
}

pub(super) struct ActorCandidate {
    pub chunk: ChunkPos,
    pub row: Result<ActorRow>,
}

pub(super) struct ChunkRow {
    pub pos: ChunkPos,
    pub palette: Vec<ContentId>,
    pub cells: Vec<u16>,
}

#[derive(Clone)]
pub(super) struct ActorRow {
    pub uuid: [u8; 16],
    pub id: ContentId,
    pub chunk: ChunkPos,
    pub pose: [f32; 10],
    pub anchor: Option<(BlockPos, ContentId)>,
    pub state: serde_json::Map<String, serde_json::Value>,
}

pub(super) struct LoadBatch {
    pub catalog: Catalog,
    pub chunk: ChunkRow,
    pub actors: Vec<ActorRow>,
}

impl Storage {
    pub fn open(path: &Path) -> Result<Self> {
        let mut connection = Connection::open(path)?;
        let journal: String =
            connection.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        if journal != "wal" {
            return Err(WorldFileError::Invalid("SQLite could not enable WAL"));
        }
        let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        match version {
            0 => {
                let populated: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%')",
                    [],
                    |row| row.get(0),
                )?;
                if populated {
                    return Err(WorldFileError::Version(version));
                }
                tx.execute_batch(SCHEMA)?;
                tx.pragma_update(None, "user_version", VERSION)?;
            }
            VERSION => {
                let meta_version: i64 =
                    tx.query_row("SELECT format_version FROM meta WHERE id = 1", [], |row| {
                        row.get(0)
                    })?;
                if meta_version != VERSION {
                    return Err(WorldFileError::Version(meta_version));
                }
            }
            _ => return Err(WorldFileError::Version(version)),
        }
        tx.commit()?;
        Ok(Self(connection))
    }

    pub fn save(&mut self, batch: SaveBatch) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut packs = required_packs(&tx)?;
        let mut previous = HashSet::new();
        for chunk in &batch.chunks {
            let [x, y, z] = chunk.pos.to_array();
            let mut statement = tx.prepare_cached(CHUNK_ACTORS)?;
            let old = statement.query_map([x, y, z], |row| row.get::<_, [u8; 16]>(0))?;
            for uuid in old {
                previous.insert(uuid?);
            }
            write_chunk(&tx, chunk, &mut packs)?;
        }
        let positions: HashSet<_> = batch.chunks.iter().map(|chunk| chunk.pos).collect();
        for (uuid, candidate) in batch.actors {
            if previous.remove(&uuid) || positions.contains(&candidate.chunk) {
                write_actor(&tx, candidate.row?, &mut packs)?;
            }
        }
        for removed in previous {
            tx.execute("DELETE FROM actors WHERE uuid = ?1", [removed])?;
        }
        let packs = serde_json::to_string(&packs)?;
        tx.execute(
            "UPDATE meta SET required_packs = ?1 WHERE id = 1 AND required_packs <> ?1",
            [packs],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn load(&mut self, pos: ChunkPos) -> Result<LoadBatch> {
        let tx = self.0.transaction()?;
        let catalog = load_catalog(&tx)?;
        let [x, y, z] = pos.to_array();
        let (palette, data): (Vec<u8>, Vec<u8>) = tx
            .query_row(
                "SELECT palette, indices FROM chunks WHERE x = ?1 AND y = ?2 AND z = ?3",
                [x, y, z],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(WorldFileError::MissingChunk(pos))?;
        let palette = read_palette(&palette, &catalog)?;
        let cells = read_cells(&data, palette.len())?;
        let mut statement = tx.prepare_cached(CHUNK_ACTORS)?;
        let mut rows = statement.query([x, y, z])?;
        let mut actors = Vec::new();
        while let Some(row) = rows.next()? {
            actors.push(read_actor(row, pos)?);
        }
        Ok(LoadBatch {
            catalog,
            chunk: ChunkRow {
                pos,
                palette,
                cells,
            },
            actors,
        })
    }
}

fn required_packs(connection: &Connection) -> Result<BTreeSet<String>> {
    let packs: String =
        connection.query_row("SELECT required_packs FROM meta WHERE id = 1", [], |row| {
            row.get(0)
        })?;
    Ok(serde_json::from_str(&packs)?)
}

fn load_catalog(connection: &Connection) -> Result<Catalog> {
    let mut statement = connection.prepare_cached("SELECT id, content_id FROM block_types")?;
    let mut rows = statement.query([])?;
    let mut blocks = HashMap::new();
    while let Some(row) = rows.next()? {
        blocks.insert(row.get(0)?, read_id(row.get(1)?, ContentKind::Block)?);
    }
    Ok(Catalog {
        packs: required_packs(connection)?.into_iter().collect(),
        blocks,
    })
}

fn read_id(value: String, expected: ContentKind) -> Result<ContentId> {
    let id: ContentId = value.parse()?;
    if id.kind() != expected {
        return Err(crate::common::ContentIdError::WrongKind { id, expected }.into());
    }
    Ok(id)
}

fn write_chunk(tx: &Transaction<'_>, chunk: &ChunkRow, packs: &mut BTreeSet<String>) -> Result<()> {
    let mut palette = Vec::with_capacity(chunk.palette.len() * 8);
    for id in &chunk.palette {
        packs.insert(id.pack().to_owned());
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
    let [x, y, z] = chunk.pos.to_array();
    tx.execute(
        "INSERT INTO chunks VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(x, y, z) DO UPDATE SET palette = excluded.palette, indices = excluded.indices
         WHERE chunks.palette <> excluded.palette OR chunks.indices <> excluded.indices",
        params![x, y, z, palette, write_cells(&chunk.cells)],
    )?;
    Ok(())
}

fn write_cells(cells: &[u16]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for run in cells.chunk_by(|a, b| a == b) {
        bytes.extend((run.len() as u16).to_le_bytes());
        bytes.extend(run[0].to_le_bytes());
    }
    bytes
}

fn read_palette(bytes: &[u8], catalog: &Catalog) -> Result<Vec<ContentId>> {
    if bytes.is_empty() || bytes.len() % 8 != 0 || bytes.len() / 8 > CELL_COUNT {
        return Err(WorldFileError::Invalid("invalid chunk palette length"));
    }
    bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|&key| {
            catalog
                .blocks
                .get(&i64::from_le_bytes(key))
                .cloned()
                .ok_or(WorldFileError::Invalid(
                    "chunk palette refers to an unknown block type key",
                ))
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

fn write_actor(tx: &Transaction<'_>, actor: ActorRow, packs: &mut BTreeSet<String>) -> Result<()> {
    packs.insert(actor.id.pack().to_owned());
    let [x, y, z] = actor.chunk.to_array();
    let pose: Vec<_> = actor.pose.into_iter().flat_map(f32::to_le_bytes).collect();
    let (ax, ay, az, replacement) = match actor.anchor {
        Some((anchor, replacement)) => {
            packs.insert(replacement.pack().to_owned());
            (
                Some(anchor.x),
                Some(anchor.y),
                Some(anchor.z),
                Some(replacement.to_string()),
            )
        }
        None => (None, None, None, None),
    };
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
    Ok(ActorRow {
        uuid: row.get(0)?,
        id: read_id(row.get(1)?, ContentKind::Actor)?,
        chunk,
        pose,
        anchor,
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
