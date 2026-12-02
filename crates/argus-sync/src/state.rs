//! What the parts of the sync service share: the options, the last good board of each key, the
//! current cards and the watcher's health counters.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError, RwLock};

use argus_board::Board;
use argus_core::Config;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::cache::KeyCache;
use crate::delta::BoardDelta;
use crate::projects::ProjectsCache;
use crate::{Hooks, SyncOptions};

/// Empties `dirty` and `versions`: nothing reads them any more, so every save by the server
/// clears what the CLI keeps adding.
pub(crate) fn clear_marks(b: &mut Board) {
    if let Some(o) = b.as_object_mut() {
        o.insert("dirty".into(), json!({}));
        o.insert("versions".into(), json!({}));
    }
}

/// What listens for a project board that was exported again; it is given the key.
pub(crate) type BoardListener = Arc<dyn Fn(&str) + Send + Sync>;

/// The shared state.
pub(crate) struct State {
    pub opts: SyncOptions,
    pub hooks: Hooks,
    pub boards: RwLock<HashMap<String, Arc<Board>>>,
    pub cards: RwLock<Vec<Value>>,
    pub errors: AtomicU64,
    pub last_event_at: Mutex<Option<String>>,
    pub stopped: AtomicBool,
    pub portfolio_pending: AtomicBool,
    pub listeners: Mutex<Vec<BoardListener>>,
    /// Counts what can change the project list: board exports and board events.
    pub generation: AtomicU64,
    pub projects: ProjectsCache,
    /// The last export of each key; taken out while an export of that key runs.
    pub caches: Mutex<HashMap<String, KeyCache>>,
    pub deltas: broadcast::Sender<Arc<BoardDelta>>,
}

const DELTA_CAPACITY: usize = 256;

impl State {
    pub fn new(opts: SyncOptions) -> Self {
        State {
            opts,
            hooks: Hooks::default(),
            boards: RwLock::new(HashMap::new()),
            cards: RwLock::new(Vec::new()),
            errors: AtomicU64::new(0),
            last_event_at: Mutex::new(None),
            stopped: AtomicBool::new(true),
            portfolio_pending: AtomicBool::new(false),
            listeners: Mutex::new(Vec::new()),
            generation: AtomicU64::new(0),
            projects: ProjectsCache::default(),
            caches: Mutex::new(HashMap::new()),
            deltas: broadcast::channel(DELTA_CAPACITY).0,
        }
    }

    pub fn coord_home(&self) -> &Path {
        &self.opts.paths.coord_home
    }

    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    pub fn config(&self) -> Config {
        self.opts
            .config
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The last good board of a key: a pointer copy of the shared board, never a deep copy.
    pub fn board(&self, key: &str) -> Option<Arc<Board>> {
        self.boards
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .cloned()
    }

    /// Reads from the last good board of a key under the lock, without copying the board.
    pub fn with_board<R>(&self, key: &str, read: impl FnOnce(&Board) -> R) -> Option<R> {
        self.boards
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .map(|b| read(b.as_ref()))
    }

    pub fn keep_board(&self, key: &str, board: Arc<Board>) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.boards
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_owned(), board);
    }

    /// Tells every listener that the board of a project was exported.
    pub fn announce(&self, key: &str) {
        let now: Vec<BoardListener> = self
            .listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        for listener in now {
            listener(key);
        }
    }

    /// Takes the last export of a key; the export puts it back, updated, when it succeeds.
    pub fn take_cache(&self, key: &str) -> Option<KeyCache> {
        self.caches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(key)
    }

    pub fn put_cache(&self, key: &str, cache: KeyCache) {
        self.caches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_owned(), cache);
    }

    /// Forgets what a key last exported, so its next export is a full replace.
    pub fn forget_cache(&self, key: &str) {
        drop(self.take_cache(key));
    }

    /// Sends a delta to whoever listens; nobody listening is fine.
    pub fn send_delta(&self, delta: BoardDelta) {
        drop(self.deltas.send(Arc::new(delta)));
    }

    pub fn set_cards(&self, cards: Vec<Value>) {
        *self.cards.write().unwrap_or_else(PoisonError::into_inner) = cards;
    }

    pub fn noticed(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        *self
            .last_event_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(argus_core::clock::now_iso());
    }

    pub fn warn(&self, msg: &str, key: &str, err: &dyn std::fmt::Display) {
        self.opts.log.warn(
            msg,
            json!({ "key": key, "err": { "message": err.to_string() } }),
        );
    }
}
