//! The per-board gate: one commit, import or flush at a time, and the board lock the gate holds
//! between a commit and its flush.

use std::cell::RefCell;
use std::collections::HashSet;
use std::fs;
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use argus_board::Board;
use argus_board::error::BoardError;
use argus_board::store::{BoardLock, board_dir, board_path, try_lock};
use sha1::{Digest, Sha1};

const LOCK_WAIT: Duration = Duration::from_secs(5);
const LOCK_PAUSE: Duration = Duration::from_millis(20);
const GATE_PAUSE: Duration = Duration::from_millis(1);
/// How long after our write a write by somebody else can still carry the same mtime: a clock
/// tick on NTFS, two seconds on FAT.
const SETTLE_MS: i64 = 2_000;

thread_local! {
    /// The gates this thread holds, by entry address.
    static HELD: RefCell<HashSet<usize>> = RefCell::new(HashSet::new());
}

/// Length and modified time (milliseconds) of a board file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    pub len: i64,
    pub mtime: i64,
}

/// The stamp of the board file, or `None` when it is not there.
pub(super) fn stat(home: &Path, key: &str) -> Option<Stamp> {
    let meta = fs::metadata(board_path(home, key)).ok()?;
    let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(Stamp {
        len: i64::try_from(meta.len()).ok()?,
        mtime: i64::try_from(mtime.as_millis()).ok()?,
    })
}

/// The sha of the bytes of the board file, or `None` when it cannot be read.
pub(super) fn file_sha(home: &Path, key: &str) -> Option<Vec<u8>> {
    let bytes = fs::read(board_path(home, key)).ok()?;
    Some(Sha1::digest(bytes).to_vec())
}

fn settled(stamp: Stamp) -> bool {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    now.saturating_sub(stamp.mtime) > SETTLE_MS
}

/// What a gate guards.
#[derive(Default)]
pub(super) struct Gate {
    /// The board lock, held while a commit is not in the file yet.
    pub lock: Option<BoardLock>,
    /// The stamp the file had when we last wrote or imported it.
    pub exported: Option<Stamp>,
    /// The sha of the bytes of our last write, kept until the clock is past its stamp.
    pub written: Option<Vec<u8>>,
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

    /// Whether the file, now at `stamp`, is the one we last wrote or imported. A stamp alone
    /// matches a write made in the same clock tick with the same length, so until the clock is
    /// past our own write the bytes are compared too. An unreadable file trusts the stamp.
    pub(super) fn is_ours(&mut self, home: &Path, key: &str, stamp: Stamp) -> bool {
        if self.exported != Some(stamp) {
            return false;
        }
        let Some(sha) = &self.written else {
            return true;
        };
        let Some(found) = file_sha(home, key) else {
            return true;
        };
        if found != *sha {
            return false;
        }
        if settled(stamp) {
            self.written = None;
        }
        true
    }
}

/// The gate of one board, held by this thread until dropped.
pub(super) struct Held<'a> {
    guard: MutexGuard<'a, Gate>,
    id: usize,
}

impl Deref for Held<'_> {
    type Target = Gate;

    fn deref(&self) -> &Gate {
        &self.guard
    }
}

impl DerefMut for Held<'_> {
    fn deref_mut(&mut self) -> &mut Gate {
        &mut self.guard
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        HELD.with(|held| held.borrow_mut().remove(&self.id));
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

    fn id(&self) -> usize {
        std::ptr::from_ref(self).addr()
    }

    /// This thread holds the gate already (a commit whose closure reads its own board).
    pub(super) fn held_here(&self) -> bool {
        let id = self.id();
        HELD.with(|held| held.borrow().contains(&id))
    }

    fn held<'a>(&'a self, guard: MutexGuard<'a, Gate>) -> Held<'a> {
        let id = self.id();
        HELD.with(|held| held.borrow_mut().insert(id));
        Held { guard, id }
    }

    /// The gate without waiting, `None` while another thread holds it.
    pub(super) fn try_enter(&self) -> Option<Held<'_>> {
        if self.held_here() {
            return None;
        }
        match self.gate.try_lock() {
            Ok(guard) => Some(self.held(guard)),
            Err(TryLockError::Poisoned(p)) => Some(self.held(p.into_inner())),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    /// The gate, waiting up to 5 s. [`BoardError::Locked`] when it stays taken, and at once when
    /// this thread holds it already: the gate is not reentrant, and two commits that wait on
    /// each other's board end in an error instead of hanging.
    pub(super) fn enter(&self, key: &str) -> Result<Held<'_>, BoardError> {
        if self.held_here() {
            return Err(BoardError::Locked(key.to_owned()));
        }
        let deadline = Instant::now() + LOCK_WAIT;
        loop {
            if let Some(held) = self.try_enter() {
                return Ok(held);
            }
            if Instant::now() > deadline {
                return Err(BoardError::Locked(key.to_owned()));
            }
            std::thread::sleep(GATE_PAUSE);
        }
    }
}
