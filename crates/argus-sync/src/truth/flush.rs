//! Writing a board to `board.json`: the commits that landed since the last write go out as one
//! file, only if the file is still the one we wrote (compare and swap on its stamp).

use std::io;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use argus_board::error::BoardError;
use argus_board::store::save_board;
use argus_core::counters::{self, Counter};

use super::gate::{Entry, Gate, file_sha, stat};
use super::hub::Hub;
use super::import;

/// Flushes a board if it owes a write.
pub(super) fn flush(hub: &Hub, key: &str) -> Result<(), BoardError> {
    let entry = hub.entry(key)?;
    let mut gate = entry.enter(key)?;
    flush_locked(hub, key, &entry, &mut gate)
}

/// [`flush`] with the gate in hand. The stamp and sha of our write go on the gate before the
/// fallible row update, so a retry knows the file as ours.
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
    import::refresh(hub, key, entry, gate)?;
    let Some(board) = hub.current(key)? else {
        return Ok(());
    };
    let seq = entry.committed.load(Ordering::SeqCst);
    save_board(hub.home(), &board)?;
    let written = stat(hub.home(), key).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    gate.exported = Some(written);
    gate.written = file_sha(hub.home(), key);
    gate.base = Some(Arc::clone(&board));
    hub.mark_exported(key, written, &board)?;
    entry.flushed.store(seq, Ordering::SeqCst);
    gate.lock = None;
    counters::bump(Counter::BoardFlushes);
    Ok(())
}
