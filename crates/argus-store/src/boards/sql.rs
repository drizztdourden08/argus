//! Loading a board from its rows and committing the rows that changed.

use rusqlite::{Connection, params};
use serde_json::Value;

use super::diff::{RowDiff, diff_rows};
use super::rows::{DocRow, FieldKind, FieldRow, Rows, join, split};
use super::state::{read_state, write_seq};
use crate::StoreError;

fn load_fields(conn: &Connection, scope: &str) -> Result<Vec<FieldRow>, StoreError> {
    let mut stmt = conn
        .prepare("SELECT field, ord, kind, json FROM board_fields WHERE scope = ?1 ORDER BY ord")?;
    let raw: Vec<(String, i64, String, String)> = stmt
        .query_map([scope], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<Result<_, _>>()?;
    raw.into_iter()
        .map(|(field, ord, kind, json)| {
            Ok(FieldRow {
                field,
                ord,
                kind: FieldKind::parse(&kind)?,
                json,
            })
        })
        .collect()
}

fn load_docs(conn: &Connection, scope: &str) -> Result<Vec<DocRow>, StoreError> {
    let mut stmt =
        conn.prepare("SELECT coll, id, ord, json FROM board_docs WHERE scope = ?1 ORDER BY ord")?;
    let docs = stmt
        .query_map([scope], |r| {
            Ok(DocRow {
                coll: r.get(0)?,
                id: r.get(1)?,
                ord: r.get(2)?,
                json: r.get(3)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(docs)
}

/// The board of a scope, or `None` when it was never committed.
///
/// # Errors
/// A SQLite failure or a stored row that is not valid.
pub fn load(conn: &Connection, scope: &str) -> Result<Option<Value>, StoreError> {
    if read_state(conn, scope)?.is_none() {
        return Ok(None);
    }
    let rows = Rows {
        fields: load_fields(conn, scope)?,
        docs: load_docs(conn, scope)?,
    };
    join(rows).map(Some)
}

fn write_diff(conn: &Connection, scope: &str, seq: i64, diff: &RowDiff) -> Result<(), StoreError> {
    let mut drop_field =
        conn.prepare("DELETE FROM board_fields WHERE scope = ?1 AND field = ?2")?;
    for field in &diff.fields_gone {
        drop_field.execute(params![scope, field])?;
    }
    let mut drop_doc =
        conn.prepare("DELETE FROM board_docs WHERE scope = ?1 AND coll = ?2 AND id = ?3")?;
    for (coll, id) in &diff.docs_gone {
        drop_doc.execute(params![scope, coll, id])?;
    }
    let mut put_field = conn.prepare(
        "INSERT INTO board_fields (scope, field, ord, kind, json) VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT(scope, field) DO UPDATE SET \
         ord = excluded.ord, kind = excluded.kind, json = excluded.json",
    )?;
    for f in &diff.fields_put {
        put_field.execute(params![scope, f.field, f.ord, f.kind.as_str(), f.json])?;
    }
    let mut put_doc = conn.prepare(
        "INSERT INTO board_docs (scope, coll, id, ord, json, seq) VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT(scope, coll, id) DO UPDATE SET \
         ord = excluded.ord, json = excluded.json, seq = excluded.seq",
    )?;
    for d in &diff.docs_put {
        put_doc.execute(params![scope, d.coll, d.id, d.ord, d.json, seq])?;
    }
    Ok(())
}

/// Writes the rows that differ between `before` and `after` and bumps `seq`; nothing is written
/// when they are the same. Returns the sequence number now current. Run it inside the caller's
/// transaction.
///
/// # Errors
/// A board is not an object, or a SQLite failure.
pub fn commit(
    conn: &Connection,
    scope: &str,
    before: Option<&Value>,
    after: &Value,
) -> Result<i64, StoreError> {
    let state = read_state(conn, scope)?;
    let old = before.map(split).transpose()?.unwrap_or_default();
    let diff = diff_rows(&old, &split(after)?);
    if diff.is_clean() && state.is_some() {
        return Ok(state.map_or(0, |s| s.seq));
    }
    let seq = state.map_or(0, |s| s.seq) + 1;
    write_diff(conn, scope, seq, &diff)?;
    write_seq(conn, scope, seq)?;
    Ok(seq)
}
