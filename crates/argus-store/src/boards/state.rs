//! The per-board state row: the sequence number and what was last written to `board.json`.

use rusqlite::{Connection, OptionalExtension, params};
use sha1::{Digest, Sha1};

use crate::StoreError;

/// Where the truth and the exported file stand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardState {
    /// Bumped by every commit that changes a row.
    pub seq: i64,
    /// The `seq` the file was last written at.
    pub exported_seq: i64,
    /// The byte length of the file as written.
    pub exported_len: i64,
    /// Its modified time as written, in milliseconds.
    pub exported_mtime: i64,
    /// The sha1 of its text, when recorded.
    pub exported_sha: Option<String>,
}

/// The state of a board, or `None` when it was never committed.
///
/// # Errors
/// A SQLite failure.
pub fn read_state(conn: &Connection, scope: &str) -> Result<Option<BoardState>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT seq, exported_seq, exported_len, exported_mtime, exported_sha \
             FROM board_state WHERE scope = ?1",
            [scope],
            |r| {
                Ok(BoardState {
                    seq: r.get(0)?,
                    exported_seq: r.get(1)?,
                    exported_len: r.get(2)?,
                    exported_mtime: r.get(3)?,
                    exported_sha: r.get(4)?,
                })
            },
        )
        .optional()?)
}

/// Sets `seq` to `seq` (creating the state row).
pub(super) fn write_seq(conn: &Connection, scope: &str, seq: i64) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO board_state (scope, seq) VALUES (?1, ?2) \
         ON CONFLICT(scope) DO UPDATE SET seq = excluded.seq",
        params![scope, seq],
    )?;
    Ok(())
}

fn stamp_docs(conn: &Connection, scope: &str) -> Result<(), StoreError> {
    let mut read = conn.prepare("SELECT coll, id, json FROM board_docs WHERE scope = ?1")?;
    let rows: Vec<(String, String, String)> = read
        .query_map([scope], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    conn.execute("DELETE FROM board_exported WHERE scope = ?1", [scope])?;
    let mut write = conn
        .prepare("INSERT INTO board_exported (scope, coll, id, sha) VALUES (?1, ?2, ?3, ?4)")?;
    for (coll, id, json) in rows {
        let sha = argus_core::config::hex(&Sha1::digest(json.as_bytes()));
        write.execute(params![scope, coll, id, sha])?;
    }
    Ok(())
}

/// Records that the file now holds the truth as of the current `seq`: its length, modified time
/// and sha1, and the sha1 of every doc as exported.
///
/// # Errors
/// A SQLite failure.
pub fn mark_exported(
    conn: &Connection,
    scope: &str,
    len: i64,
    mtime: i64,
    sha: &str,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE board_state SET exported_seq = seq, exported_len = ?2, exported_mtime = ?3, \
         exported_sha = ?4 WHERE scope = ?1",
        params![scope, len, mtime, sha],
    )?;
    stamp_docs(conn, scope)
}
