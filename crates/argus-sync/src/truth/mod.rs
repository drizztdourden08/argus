//! The board truth of the server: SQLite holds every board, hot boards sit in memory, and
//! `board.json` is an export the flusher keeps equal to the truth. Whenever a board lock is free
//! the file equals the truth; a commit takes the lock (marked `argus-server <pid> <boot>`) and
//! the flush that follows releases it.

mod commit;
mod conflict;
mod flush;
mod gate;
mod hub;
mod import;
mod memory;
mod recover;
mod worker;

use std::cell::Cell;
use std::path::Path;
use std::sync::{Arc, OnceLock, PoisonError};
use std::time::Duration;

use argus_board::Board;
use argus_board::error::BoardError;
use argus_board::store::truth::{BoardTruth, Mutation, install, uninstall};

use crate::state::State;
use hub::Hub;

const IMPORT_RETRIES: u32 = 5;
const IMPORT_RETRY: Duration = Duration::from_secs(2);

thread_local! {
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// True while this thread runs inside a truth commit. The coord HTTP client must refuse to
/// serve a verb then: a served verb would queue behind the commit it is part of.
#[must_use]
pub fn inside_commit() -> bool {
    DEPTH.with(|d| d.get() > 0)
}

static FLAG: OnceLock<fn(bool)> = OnceLock::new();

/// Sets the function every commit calls with `true` when it starts on a thread and `false`
/// when it ends (the coord client's deadlock guard). Set once, at boot.
pub fn on_commit_flag(flag: fn(bool)) {
    FLAG.get_or_init(|| flag);
}

fn flag(inside: bool) {
    if let Some(f) = FLAG.get() {
        f(inside);
    }
}

/// Marks the thread as inside a commit until dropped, also on an error.
pub(crate) struct InCommit;

impl InCommit {
    pub(crate) fn enter() -> InCommit {
        DEPTH.with(|d| d.set(d.get() + 1));
        flag(true);
        InCommit
    }
}

impl Drop for InCommit {
    fn drop(&mut self) {
        let left = DEPTH.with(|d| {
            d.set(d.get().saturating_sub(1));
            d.get()
        });
        flag(left > 0);
    }
}

/// What the owner and the activity log hear of a board the truth had to merge.
pub trait TruthEvents: Send + Sync {
    /// The file of `key` changed behind the truth; both sides were merged and kept in `backup`.
    fn conflict(&self, key: &str, backup: &Path);
}

/// The truth service of one coord home.
pub struct Truth {
    hub: Arc<Hub>,
    worker: worker::Worker,
}

impl Truth {
    /// Recovers every board (see `recover`), starts the flusher and installs the truth for the
    /// coord home of `state`. Run it before the sync service starts. `events` hears of every
    /// merge, the ones of recovery too.
    pub(crate) fn start(state: &Arc<State>, events: Arc<dyn TruthEvents>) -> Arc<Truth> {
        state.keep_runtime();
        let (hub, rx) = Hub::new(Arc::clone(state));
        hub.set_events(events);
        recover::run(&hub);
        let worker = worker::Worker::spawn(Arc::clone(&hub), rx);
        let truth = Arc::new(Truth { hub, worker });
        install(
            state.coord_home(),
            Arc::clone(&truth) as Arc<dyn BoardTruth>,
        );
        *state.truth.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&truth));
        truth
    }

    /// Flushes every dirty board, releases every lock and gives the boards back to the files.
    /// A commit from a caller that found the truth before the uninstall still lands: once
    /// stopping is set it flushes itself, and the truth stays installed until the locks are free.
    pub(crate) fn stop(&self) {
        let state = &self.hub.state;
        self.hub.stop_now();
        self.worker.stop();
        self.hub.flush_all();
        self.hub.release_all();
        uninstall(state.coord_home());
        *state.truth.write().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// The watcher saw `board.json` of `key` change: nothing when it is our own flush, else an
    /// import under the lock. A failed import (the lock stayed taken, a hand edit that does not
    /// parse yet) is tried again 2 s later, a few times.
    pub(crate) fn file_changed(self: &Arc<Self>, key: &str) {
        self.take_in(key, IMPORT_RETRIES);
    }

    /// Takes in the file of `key` now if it is not our own last write (a resync after a hand
    /// edit). Blocking.
    pub(crate) fn import_file(&self, key: &str) -> Result<(), BoardError> {
        self.hub.file_changed(key)
    }

    fn take_in(self: &Arc<Self>, key: &str, left: u32) {
        let Err(e) = self.hub.file_changed(key) else {
            return;
        };
        self.hub.warn("board import failed", key, &e);
        if left == 0 || self.hub.stopping() {
            return;
        }
        let me = Arc::clone(self);
        let key = key.to_owned();
        self.hub.state.spawn(async move {
            tokio::time::sleep(IMPORT_RETRY).await;
            drop(tokio::task::spawn_blocking(move || {
                me.take_in(&key, left - 1);
            }));
        });
    }
}

impl BoardTruth for Truth {
    fn read(&self, key: &str) -> Result<Option<Arc<Board>>, BoardError> {
        self.hub.read(key)
    }

    fn mutate(&self, key: &str, create: bool, f: Mutation<'_>) -> Result<(), BoardError> {
        commit::run(&self.hub, key, create, f)
    }

    fn seq(&self, key: &str) -> Option<u64> {
        self.hub.committed(key)
    }

    fn keys(&self) -> Vec<String> {
        self.hub.keys()
    }

    fn flushed(&self, key: &str, seq: u64) -> bool {
        self.hub.is_flushed(key, seq)
    }
}
