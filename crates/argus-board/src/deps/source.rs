//! Where the dependency calls read boards from. The coord CLI runs without the server and reads
//! the files ([`DiskBoards`]); the server passes the sync service's shared copies, so a reconcile
//! that decides nothing reads no file and takes no lock.

use std::path::Path;
use std::sync::Arc;

use crate::Board;
use crate::error::BoardError;
use crate::store::read_board;

/// A reader of boards by key.
pub trait BoardSource {
    /// The board of a key, `None` when there is none.
    ///
    /// # Errors
    /// The board cannot be read.
    fn board(&self, key: &str) -> Result<Option<Arc<Board>>, BoardError>;
}

/// Boards read from the files under a home, every time.
#[derive(Debug, Clone, Copy)]
pub struct DiskBoards<'a> {
    home: &'a Path,
}

impl<'a> DiskBoards<'a> {
    /// A source over the boards under `home`.
    #[must_use]
    pub fn new(home: &'a Path) -> Self {
        DiskBoards { home }
    }
}

impl BoardSource for DiskBoards<'_> {
    fn board(&self, key: &str) -> Result<Option<Arc<Board>>, BoardError> {
        Ok(read_board(self.home, key)?.map(Arc::new))
    }
}
