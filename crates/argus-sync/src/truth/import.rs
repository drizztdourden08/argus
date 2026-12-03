//! Taking in a board file somebody else wrote: when it differs from what we last wrote it
//! replaces the truth, or, when the truth holds commits the file does not, is merged with it.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use argus_board::Board;
use argus_board::error::BoardError;
use argus_board::store::read_board_file;
use argus_core::counters::{self, Counter};

use super::commit::persist;
use super::conflict;
use super::gate::{Entry, Gate, Stamp, stat};
use super::hub::Hub;

/// The board as it stands after importing the file, if the file is not the one we wrote last.
/// The caller holds the gate and the board lock.
pub(super) fn refresh(
    hub: &Hub,
    key: &str,
    entry: &Entry,
    gate: &mut Gate,
) -> Result<Option<Arc<Board>>, BoardError> {
    let current = hub.current(key)?;
    let Some(stamp) = stat(hub.home(), key) else {
        return Ok(current);
    };
    if gate.is_ours(hub.home(), key, stamp) {
        return Ok(current);
    }
    let Some(file) = read_board_file(hub.home(), key)? else {
        return Ok(current);
    };
    counters::bump(Counter::TruthImports);
    take(hub, key, (entry, gate), (current, file), stamp)
}

fn take(
    hub: &Hub,
    key: &str,
    (entry, gate): (&Entry, &mut Gate),
    (current, file): (Option<Arc<Board>>, Board),
    stamp: Stamp,
) -> Result<Option<Arc<Board>>, BoardError> {
    let owed = !entry.is_clean();
    let board = if let Some(truth) = current.filter(|_| owed) {
        let file = Arc::new(file);
        let merged = conflict::merged(hub, key, gate, &truth, &file)?;
        let board = persist(hub, key, entry, Some(&truth), merged)?;
        gate.base = Some(file);
        hub.mark_dirty(key);
        board
    } else {
        let before = hub.current(key)?;
        let board = persist(hub, key, entry, before.as_deref(), file)?;
        if let Err(e) = hub.mark_exported(key, stamp, &board) {
            // The rows hold the file but not its stamp: the flusher writes it out again and
            // records it, then frees the lock.
            hub.warn("board import mark failed", key, &e);
            hub.mark_dirty(key);
        } else {
            entry
                .flushed
                .store(entry.committed.load(Ordering::SeqCst), Ordering::SeqCst);
        }
        gate.base = Some(Arc::clone(&board));
        board
    };
    gate.exported = Some(stamp);
    gate.written = None;
    Ok(Some(board))
}
