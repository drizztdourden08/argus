//! The install seam: a server that owns the truth of the boards of one coord home.
//!
//! Without an install every board call runs the file code (lock file, read, save). With a
//! [`BoardTruth`] installed for a home, `read_board`, `read_board_shared`, `with_board`,
//! `with_board_async` and the coord session scan go to the truth and touch no board file; the
//! truth keeps `board.json` as its own export.
//!
//! This trait is the contract the truth service (slice S3) implements:
//!
//! - `read` returns the board as the file code would return it (normalized), shared, or `None`.
//! - `mutate` runs the closure on the board under the truth's own commit and persists it as one
//!   change. `create` allows the first write of a board; without it a missing board is
//!   [`BoardError::Missing`]. A closure that changes nothing commits nothing. An error from the
//!   closure aborts the commit and is returned as it is.
//! - `seq` counts the commits of a board; `None` when the board does not exist.
//! - `keys` lists the board keys in the order the file scan gives them (directory order).
//!
//! The registry is keyed by the canonical coord home, so two spellings of one folder match.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use crate::Board;
use crate::error::BoardError;

/// A board mutation as the truth runs it: a closure over the board, called once.
pub type Mutation<'a> = &'a mut dyn FnMut(&mut Board) -> Result<(), BoardError>;

/// The owner of board truth for one coord home.
pub trait BoardTruth: Send + Sync {
    /// The board of a project, shared; `None` when it has none.
    ///
    /// # Errors
    /// The truth cannot be read.
    fn read(&self, key: &str) -> Result<Option<Arc<Board>>, BoardError>;

    /// Run `f` on the board under the truth's own commit.
    ///
    /// # Errors
    /// [`BoardError::Missing`] without a board and without `create`, or what `f` or the commit
    /// fails with.
    fn mutate(&self, key: &str, create: bool, f: Mutation<'_>) -> Result<(), BoardError>;

    /// The commit count of a board.
    fn seq(&self, key: &str) -> Option<u64>;

    /// Every board key, in the order the file scan lists them.
    fn keys(&self) -> Vec<String>;

    /// Whether commit `seq` of a board is in `board.json` (or a later one is). A truth that
    /// writes nothing out has everything flushed.
    fn flushed(&self, _key: &str, _seq: u64) -> bool {
        true
    }
}

type Registry = HashMap<PathBuf, Arc<dyn BoardTruth>>;

static TRUTHS: LazyLock<RwLock<Registry>> = LazyLock::new(RwLock::default);

fn canonical(home: &Path) -> PathBuf {
    home.canonicalize().unwrap_or_else(|_| home.to_path_buf())
}

/// Make `truth` the owner of the boards under `home`, replacing any earlier one.
pub fn install(home: &Path, truth: Arc<dyn BoardTruth>) {
    let mut map = TRUTHS.write().unwrap_or_else(PoisonError::into_inner);
    map.insert(canonical(home), truth);
}

/// Give the boards under `home` back to the files.
pub fn uninstall(home: &Path) {
    let mut map = TRUTHS.write().unwrap_or_else(PoisonError::into_inner);
    map.remove(&canonical(home));
}

/// The truth installed for `home`, if any. With nothing installed anywhere this costs one
/// read lock and no file access.
#[must_use]
pub fn lookup(home: &Path) -> Option<Arc<dyn BoardTruth>> {
    let map = TRUTHS.read().unwrap_or_else(PoisonError::into_inner);
    if map.is_empty() {
        return None;
    }
    map.get(&canonical(home)).cloned()
}

/// Run `f`, a truth call that may block (its gate, a board lock, SQLite, a file), so it does not
/// stall an async worker: through `block_in_place` on a multi-thread tokio runtime, inline
/// anywhere else (a plain thread, a blocking-pool thread, a current-thread runtime, where
/// `block_in_place` would panic).
#[must_use]
pub fn off_worker<T>(f: impl FnOnce() -> T) -> T {
    let multi = tokio::runtime::Handle::try_current()
        .is_ok_and(|rt| rt.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
    if multi {
        tokio::task::block_in_place(f)
    } else {
        f()
    }
}

/// Run a one-shot closure through a truth's `FnMut` door and give back its result.
pub(super) fn run_once<T>(
    truth: &dyn BoardTruth,
    key: &str,
    create: bool,
    f: impl FnOnce(&mut Board) -> Result<T, BoardError>,
) -> Result<T, BoardError> {
    let mut f = Some(f);
    let mut out = None;
    off_worker(|| {
        truth.mutate(key, create, &mut |board| {
            let Some(f) = f.take() else {
                return Ok(());
            };
            out = Some(f(board)?);
            Ok(())
        })
    })?;
    out.ok_or_else(|| BoardError::Missing(key.to_owned()))
}
