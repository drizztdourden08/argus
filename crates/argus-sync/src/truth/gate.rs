//! The per-board gate: one commit, import or flush at a time, and the board lock the gate holds
//! between a commit and its flush.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use argus_board::Board;
use argus_board::error::BoardError;
use argus_board::store::{BoardLock, board_dir, board_path, try_lock};

const LOCK_WAIT: Duration = Duration::from_secs(5);
const LOCK_PAUSE: Duration = Duration::from_millis(20);

/// Length and modified time (milliseconds) of a board file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    pub len: i64,
    pub mtime: i64,
}

/// The stamp of the board file, or `None` when it is not there.
pub(super) fn stat(home: &Path, key: &str) -> Option<Stamp> {
    let meta = fs::metadata(board_path(home, key)).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some(Stamp {
        len: i64::try_from(meta.len()).ok()?,
        mtime: i64::try_from(mtime.as_millis()).ok()?,
    })
}

/// What a gate guards.
#[derive(Default)]
pub(super) struct Gate {
    /// The board lock, held while a commit is not in the file yet.
    pub lock: Option<BoardLock>,
    /// The stamp the file had when we last wrote or imported it.
    pub exported: Option<Stamp>,
    /// The board as last written or imported: the base of a merge.
    pub base: Option<Arc<Board>>,
}

impl Gate {
    /// Takes the board lock if the gate does not hold it, marked as ours; waits up to 5 s for
    /// somebody else's.
    pub(super) fn hold(&mut self, home: &Path, key: &str, marker: &str) -> Result<(), BoardError> {
        if self.lock.is_some() {
            return Ok(());
        }
        let dir = board_dir(home, key);
        let deadline = Instant::now() + LOCK_WAIT;
        loop {
            if let Some(lock) = try_lock(&dir)? {
                fs::write(dir.join("board.lock"), marker)?;
                self.lock = Some(lock);
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(BoardError::Locked(key.to_owned()));
            }
            std::thread::sleep(LOCK_PAUSE);
        }
    }
}

/// One board's gate with its commit counters, readable without the gate.
pub(super) struct Entry {
    pub gate: Mutex<Gate>,
    /// Commits made.
    pub committed: AtomicU64,
    /// The commit the file holds.
    pub flushed: AtomicU64,
}

impl Entry {
    /// Every commit is in the file.
    pub(super) fn is_clean(&self) -> bool {
        self.committed.load(Ordering::SeqCst) <= self.flushed.load(Ordering::SeqCst)
    }
}
