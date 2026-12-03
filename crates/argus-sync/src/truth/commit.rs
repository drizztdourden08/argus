//! One commit: under the gate and the board lock, import what an outside writer left in the
//! file, run the change on a copy, write the rows that changed, mirror the docs and hand the
//! board to the flusher.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use argus_board::Board;
use argus_board::error::BoardError;
use argus_board::json::set;
use argus_board::store::empty_board;
use argus_board::store::truth::Mutation;
use argus_core::clock::now_iso;
use argus_core::counters::{self, Counter};

use super::InCommit;
use super::flush::flush_locked;
use super::gate::{Entry, Gate, stat};
use super::hub::Hub;
use super::{import, recover};

/// Writes `after` as the next commit of a board and makes it the hot copy.
pub(super) fn persist(
    hub: &Hub,
    key: &str,
    entry: &Entry,
    before: Option<&Board>,
    after: Board,
) -> Result<Arc<Board>, BoardError> {
    let seq = hub.store(key, before, &after)?;
    let after = Arc::new(after);
    hub.memory.put(key, Arc::clone(&after));
    entry.committed.store(seq, Ordering::SeqCst);
    hub.export(key, Arc::clone(&after));
    Ok(after)
}

/// Runs `f` on the board of `key` as one commit.
pub(super) fn run(hub: &Hub, key: &str, create: bool, f: Mutation<'_>) -> Result<(), BoardError> {
    let entry = hub.entry(key)?;
    let mut gate = entry.enter(key)?;
    let _inside = InCommit::enter();
    let gone = recover::vanished(hub, key, &entry, &mut gate)?;
    if !create && (gone || (hub.current(key)?.is_none() && stat(hub.home(), key).is_none())) {
        return Err(BoardError::Missing(key.to_owned()));
    }
    gate.hold(hub.home(), key, &hub.marker)?;
    let out = apply(hub, key, create, f, &entry, &mut gate);
    if hub.stopping()
        && let Err(e) = flush_locked(hub, key, &entry, &mut gate)
    {
        // The flusher may be gone already: a commit made while the truth stops writes its file
        // before it returns. The rows keep it if that fails; the next start flushes it.
        hub.warn("board flush failed", key, &e);
    }
    if entry.is_clean() {
        gate.lock = None;
    }
    out
}

fn apply(
    hub: &Hub,
    key: &str,
    create: bool,
    f: Mutation<'_>,
    entry: &Entry,
    gate: &mut Gate,
) -> Result<(), BoardError> {
    let before = import::refresh(hub, key, entry, gate)?;
    let mut after = match &before {
        Some(board) => Board::clone(board),
        None if create => empty_board(key),
        None => return Err(BoardError::Missing(key.to_owned())),
    };
    f(&mut after)?;
    if before.as_deref() == Some(&after) {
        return Ok(());
    }
    set(&mut after, "updatedAt", now_iso());
    persist(hub, key, entry, before.as_deref(), after)?;
    counters::bump(Counter::TruthCommits);
    hub.mark_dirty(key);
    Ok(())
}
