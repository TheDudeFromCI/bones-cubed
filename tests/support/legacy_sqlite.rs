//! Turns a current world file back into an older format, for migration
//! tests.

use bones_cubed::sqlite::chunk_from_key;
use rusqlite::Connection;
use rusqlite::types::Value;

/// Rebuilds `chunks` and `actors` in their version 7 layout: `WITHOUT ROWID`
/// tables keyed by `(x, y, z)` and the actor UUID, without `chunk_data`.
pub fn downgrade_to_v7(db: &Connection) {
    db.execute_batch(
        "DROP TABLE chunk_data;
         DROP INDEX actors_by_chunk;
         ALTER TABLE chunks RENAME TO chunks_v8;
         ALTER TABLE actors RENAME TO actors_v8;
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
         CREATE INDEX actors_by_chunk ON actors (chunk_x, chunk_y, chunk_z);",
    )
    .unwrap();
    let position = |key: i64| chunk_from_key(key).unwrap().to_array();
    let chunks: Vec<(i64, Vec<Value>)> = db
        .prepare("SELECT id, palette, indices, block_states, compositions FROM chunks_v8")
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                (1 .. 5)
                    .map(|i| row.get(i))
                    .collect::<rusqlite::Result<_>>()?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    for (key, values) in chunks {
        let [x, y, z] = position(key);
        db.execute(
            "INSERT INTO chunks VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![x, y, z, values[0], values[1], values[2], values[3]],
        )
        .unwrap();
    }
    let actors: Vec<(i64, Vec<Value>)> = db
        .prepare(
            "SELECT chunk, uuid, content_id, transform, anchor_x, anchor_y, anchor_z, replacement,
                    state, fixed_turn, logical_x, logical_y, logical_z
             FROM actors_v8",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                (1 .. 13)
                    .map(|i| row.get(i))
                    .collect::<rusqlite::Result<_>>()?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    for (key, v) in actors {
        let [x, y, z] = position(key);
        db.execute(
            "INSERT INTO actors VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            rusqlite::params![
                v[0], v[1], x, y, z, v[2], v[3], v[4], v[5], v[6], v[7], v[8], v[9], v[10], v[11]
            ],
        )
        .unwrap();
    }
    db.execute_batch(
        "DROP TABLE chunks_v8;
         DROP TABLE actors_v8;
         UPDATE meta SET format_version = 7;
         PRAGMA user_version = 7;",
    )
    .unwrap();
}
