//! Writing a board to `board.json`: the commits that landed since the last write go out as one
//! file, only if the file is still the one we wrote (compare and swap on its stamp).

use std::io;
use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use argus_board::error::BoardError;
use argus_board::store::save_board;
use argus_core::counters::{self, Counter};

use super::gate::{Entry, Gate, stat};
use super::hub::Hub;
use super::import;

/// Flushes a board if it owes a write.
pub(super) fn flush(hub: &Hub, key: &str) -> Result<(), BoardError> {
    let entry = hub.entry(key)?;
    let mut gate = entry.gate.lock().unwrap_or_else(PoisonError::into_inner);
    flush_locked(hub, key, &entry, &mut gate)
}

/// [`flush`] with the gate in hand.
pub(super) fn flush_locked(
    hub: &Hub,
    key: &str,
    entry: &Entry,
    gate: &mut Gate,
) -> Result<(), BoardError> {
    if entry.is_clean() {
        return Ok(());
    }
    gate.hold(hub.home(), key, &hub.marker)?;
    let found = stat(hub.home(), key);
    if found.is_some() && found != gate.exported {
        import::refresh(hub, key, entry, gate)?;
    }
    let Some(board) = hub.current(key)? else {
        return Ok(());
    };
    let seq = entry.committed.load(Ordering::SeqCst);
    save_board(hub.home(), &board)?;
    let written = stat(hub.home(), key).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    hub.mark_exported(key, written, &board)?;
    gate.exported = Some(written);
    gate.base = Some(board);
    entry.flushed.store(seq, Ordering::SeqCst);
    gate.lock = None;
    counters::bump(Counter::BoardFlushes);
    Ok(())
}
