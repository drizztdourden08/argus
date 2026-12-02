//! A board file that changed while the truth holds commits the file does not: the 3-way merge,
//! the backup of both sides and the word to the owner.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use argus_board::Board;
use argus_board::error::BoardError;
use argus_board::store::board_dir;
use argus_core::clock::file_stamp;
use argus_core::counters::{self, Counter};
use argus_core::fs::write_new;
use argus_store::rusqlite::params;
use serde_json::{Value, json};
use sha1::{Digest, Sha1};

use super::gate::Gate;
use super::hub::{Hub, store_err};

/// Merges the file into the truth, keeps both sides as `board.conflict.<stamp>.json` and tells
/// the owner. A doc changed on one side takes that side; changed on both, the file wins.
pub(super) fn merged(
    hub: &Hub,
    key: &str,
    gate: &Gate,
    truth: &Board,
    file: &Board,
) -> Result<Board, BoardError> {
    let base = match &gate.base {
        Some(base) => Board::clone(base),
        None => hash_base(hub, key, truth, file)?,
    };
    let out = argus_store::merge(&base, file, truth);
    let backup = backup(hub, key, file, truth)?;
    counters::bump(Counter::TruthConflicts);
    hub.report(key, &backup);
    Ok(out.board)
}

fn backup(hub: &Hub, key: &str, file: &Board, truth: &Board) -> Result<PathBuf, BoardError> {
    let path = board_dir(hub.home(), key).join(format!("board.conflict.{}.json", file_stamp()));
    let both = json!({ "file": file, "truth": truth });
    write_new(&path, serde_json::to_vec_pretty(&both)?)?;
    Ok(path)
}

fn sha(text: &str) -> String {
    argus_core::config::hex(&Sha1::digest(text.as_bytes()))
}

fn exported_shas(hub: &Hub, key: &str) -> Result<HashMap<(String, String), String>, BoardError> {
    hub.state
        .opts
        .db
        .with_conn(|conn| {
            let mut st = conn.prepare(
                "SELECT coll, id, exported_sha FROM board_docs \
                 WHERE scope = ?1 AND exported_sha IS NOT NULL",
            )?;
            let rows = st.query_map(params![key], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?;
            rows.collect::<Result<HashMap<_, _>, _>>()
        })
        .map_err(|e| store_err(&argus_store::StoreError::from(e)))
}

fn doc_texts(board: &Board) -> Result<HashMap<(String, String), String>, BoardError> {
    let rows = argus_store::split(board).map_err(|e| store_err(&e))?;
    Ok(rows
        .docs
        .into_iter()
        .map(|d| ((d.coll, d.id), d.json))
        .collect())
}

/// The board as last exported, rebuilt from the sha of each exported doc: a doc whose text
/// still has that sha on one side was not changed there, so that side's copy is the base.
fn hash_base(hub: &Hub, key: &str, truth: &Board, file: &Board) -> Result<Board, BoardError> {
    let shas = exported_shas(hub, key)?;
    let (mine, theirs) = (doc_texts(truth)?, doc_texts(file)?);
    let mut base = truth.clone();
    let ids: HashSet<&(String, String)> = mine.keys().chain(theirs.keys()).collect();
    for id in ids {
        let was = shas.get(id);
        let doc = unchanged(&mine, id, was).or_else(|| unchanged(&theirs, id, was));
        place(&mut base, id, doc)?;
    }
    Ok(base)
}

/// The text of a doc on one side when it still has the exported sha.
fn unchanged<'a>(
    texts: &'a HashMap<(String, String), String>,
    id: &(String, String),
    was: Option<&String>,
) -> Option<&'a String> {
    texts.get(id).filter(|t| Some(&sha(t)) == was)
}

fn place(
    base: &mut Board,
    (coll, id): &(String, String),
    doc: Option<&String>,
) -> Result<(), BoardError> {
    let Some(members) = base.get_mut(coll).and_then(Value::as_object_mut) else {
        return Ok(());
    };
    match doc {
        Some(text) => members.insert(id.clone(), serde_json::from_str(text)?),
        None => members.remove(id),
    };
    Ok(())
}
