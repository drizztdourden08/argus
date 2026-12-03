//! Recovery on start, before the sync service runs, one board at a time under its lock. What a
//! board file and its rows say decides:
//!
//! - (a) rows never made: import the file;
//! - (b) the file is the one we exported and nothing is owed: nothing to do, rows load on use;
//! - (c) the file is the one we exported and commits are owed (a crash): flush from the rows;
//! - (d) the file changed and nothing is owed: import it;
//! - (e) both changed: 3-way merge by the sha of each exported doc, backups, a word to the owner.
//!
//! Rows of a folder that is gone, with nothing owed, are dropped, on start and whenever a read
//! or a commit finds the folder deleted while the server runs.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;

use argus_board::error::BoardError;
use argus_board::store::{board_dir, stale_server_mark};

use super::flush::flush_locked;
use super::gate::{Entry, Gate, stat};
use super::hub::{Hub, store_err};
use super::import;

/// Recovers every board of the coord home.
pub(super) fn run(hub: &Hub) {
    for key in candidates(hub) {
        if let Err(e) = recover(hub, &key) {
            hub.warn("board recovery failed", &key, &e);
        }
    }
}

fn candidates(hub: &Hub) -> BTreeSet<String> {
    let mut keys: BTreeSet<String> = fs::read_dir(hub.home())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|d| d.path().join("board.json").exists())
        .filter_map(|d| d.file_name().to_str().map(str::to_owned))
        .collect();
    let stored = hub.state.opts.db.with_conn(|conn| {
        let mut st = conn.prepare("SELECT scope FROM board_state")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()
    });
    keys.extend(stored.unwrap_or_default());
    keys
}

/// A lock marked by a server that is gone is ours to clear (see `stale_server_mark`); a live
/// server's lock is left alone.
fn clear_old_mark(dir: &Path, ours: &str) {
    let lock = dir.join("board.lock");
    let Ok(text) = fs::read_to_string(&lock) else {
        return;
    };
    if stale_server_mark(&text, ours) {
        fs::remove_file(lock).ok();
    }
}

fn recover(hub: &Hub, key: &str) -> Result<(), BoardError> {
    let entry = hub.entry(key)?;
    let mut gate = entry.enter(key)?;
    clear_old_mark(&board_dir(hub.home(), key), &hub.marker);
    let Some(stamp) = stat(hub.home(), key) else {
        return if entry.is_clean() {
            forget(hub, key, &entry, &mut gate)
        } else {
            flush_locked(hub, key, &entry, &mut gate)
        };
    };
    if gate.exported == Some(stamp) && entry.is_clean() {
        return Ok(());
    }
    gate.hold(hub.home(), key, &hub.marker)?;
    import::refresh(hub, key, &entry, &mut gate)?;
    flush_locked(hub, key, &entry, &mut gate)?;
    if entry.is_clean() {
        gate.lock = None;
    }
    Ok(())
}

/// A board whose file is gone while every commit of it was in the file: its folder was
/// deleted. It is forgotten, so nothing writes it back. The caller holds the gate.
pub(super) fn vanished(
    hub: &Hub,
    key: &str,
    entry: &Entry,
    gate: &mut Gate,
) -> Result<bool, BoardError> {
    if !entry.is_clean()
        || entry.committed.load(Ordering::SeqCst) == 0
        || stat(hub.home(), key).is_some()
    {
        return Ok(false);
    }
    forget(hub, key, entry, gate)?;
    Ok(true)
}

/// Drops the rows, the hot copy and the gate state of a board whose folder is gone: a board
/// made again under that key starts from commit 1 and is flushed. The caller holds the gate.
fn forget(hub: &Hub, key: &str, entry: &Entry, gate: &mut Gate) -> Result<(), BoardError> {
    hub.drop_hot(key);
    entry.committed.store(0, Ordering::SeqCst);
    entry.flushed.store(0, Ordering::SeqCst);
    *gate = Gate {
        lock: gate.lock.take(),
        ..Gate::default()
    };
    hub.state
        .opts
        .db
        .tx(|tx| {
            for table in [
                "board_fields",
                "board_docs",
                "board_exported",
                "board_state",
            ] {
                tx.conn()
                    .execute(&format!("DELETE FROM {table} WHERE scope = ?1"), [key])?;
            }
            Ok(())
        })
        .map_err(|e| store_err(&e))
}
