//! The hot boards: shared copies kept in memory, dropped after ten idle minutes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use argus_board::Board;

const IDLE: Duration = Duration::from_secs(600);

type Slots = HashMap<String, (Arc<Board>, Instant)>;

/// Hot boards by key.
#[derive(Default)]
pub(super) struct Memory {
    boards: Mutex<Slots>,
}

impl Memory {
    fn map(&self) -> MutexGuard<'_, Slots> {
        self.boards.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The board, counted as used now.
    pub(super) fn get(&self, key: &str) -> Option<Arc<Board>> {
        let mut map = self.map();
        let slot = map.get_mut(key)?;
        slot.1 = Instant::now();
        Some(Arc::clone(&slot.0))
    }

    pub(super) fn put(&self, key: &str, board: Arc<Board>) {
        self.map().insert(key.to_owned(), (board, Instant::now()));
    }

    pub(super) fn remove(&self, key: &str) {
        self.map().remove(key);
    }

    /// Drops the boards idle for ten minutes that `busy` does not name.
    pub(super) fn evict_idle(&self, busy: impl Fn(&str) -> bool) {
        self.map()
            .retain(|key, (_, used)| used.elapsed() < IDLE || busy(key));
    }
}
