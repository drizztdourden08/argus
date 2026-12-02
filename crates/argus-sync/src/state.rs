//! What the parts of the sync service share: the options, the last good board of each key, the
//! current cards and the watcher's health counters.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError, RwLock};

use argus_board::Board;
use argus_board::agent_archive::AgentArchive;
use argus_core::Config;
use argus_store::StoreError;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::cache::KeyCache;
use crate::delta::BoardDelta;
use crate::projects::ProjectsCache;
use crate::truth::Truth;
use crate::{Hooks, SyncOptions};

/// Empties `dirty` and `versions`: nothing reads them any more, so every save by the server
/// clears what the CLI keeps adding.
pub(crate) fn clear_marks(b: &mut Board) {
    if let Some(o) = b.as_object_mut() {
        o.insert("dirty".into(), json!({}));
        o.insert("versions".into(), json!({}));
    }
}

/// The last good board of a key: the parsed copy, and the old ended agents kept apart from it.
#[derive(Clone)]
pub(crate) struct Kept {
    pub board: Arc<Board>,
    pub archive: Arc<AgentArchive>,
}

/// The shared state.
pub(crate) struct State {
    pub opts: SyncOptions,
    pub hooks: Hooks,
    pub boards: RwLock<HashMap<String, Kept>>,
    pub cards: RwLock<Vec<Value>>,
    pub errors: AtomicU64,
    pub last_event_at: Mutex<Option<String>>,
    pub stopped: AtomicBool,
    pub portfolio_pending: AtomicBool,
    /// Counts what can change the project list: board exports and board events.
    pub generation: AtomicU64,
    pub projects: ProjectsCache,
    /// The last export of each key; taken out while an export of that key runs.
    pub caches: Mutex<HashMap<String, KeyCache>>,
    /// One lock per key: its exports and its hard reset run one at a time, so the kept cache
    /// always matches what the store holds.
    pub export_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    pub deltas: broadcast::Sender<Arc<BoardDelta>>,
    /// The truth service, while it owns the boards of the home.
    pub truth: RwLock<Option<Arc<Truth>>>,
    /// The server's runtime, kept at start for the background tasks a plain thread starts.
    pub runtime: OnceLock<tokio::runtime::Handle>,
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
            generation: AtomicU64::new(0),
            projects: ProjectsCache::default(),
            caches: Mutex::new(HashMap::new()),
            export_locks: Mutex::new(HashMap::new()),
            deltas: broadcast::channel(DELTA_CAPACITY).0,
            truth: RwLock::new(None),
            runtime: OnceLock::new(),
        }
    }

    /// Keeps the runtime of the caller, so [`Self::spawn`] works from a plain thread too.
    pub fn keep_runtime(&self) {
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let _ = self.runtime.set(rt);
        }
    }

    /// Runs `task` in the background on the server's runtime. A truth commit exports on the
    /// thread that commits, which can be a plain thread (the truth's flusher, a relay job):
    /// there `tokio::spawn` would panic halfway through the commit.
    pub fn spawn(&self, task: impl std::future::Future<Output = ()> + Send + 'static) {
        let rt = tokio::runtime::Handle::try_current()
            .ok()
            .or_else(|| self.runtime.get().cloned());
        match rt {
            Some(rt) => drop(rt.spawn(task)),
            None => self.warn("background task dropped", "", &"no runtime"),
        }
    }

    /// The truth service, when it is running.
    pub fn truth(&self) -> Option<Arc<Truth>> {
        self.truth
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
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
            .map(|k| Arc::clone(&k.board))
    }

    /// The last good board of a key with the agents kept apart from it, as one pair: a board
    /// and an archive read separately could come from two exports.
    pub fn kept(&self, key: &str) -> Option<(Arc<Board>, Arc<AgentArchive>)> {
        let boards = self.boards.read().unwrap_or_else(PoisonError::into_inner);
        let k = boards.get(key)?;
        Some((Arc::clone(&k.board), Arc::clone(&k.archive)))
    }

    /// Reads from the last good board of a key under the lock, without copying the board.
    pub fn with_board<R>(&self, key: &str, read: impl FnOnce(&Board) -> R) -> Option<R> {
        self.boards
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .map(|k| read(k.board.as_ref()))
    }

    pub fn keep_board(&self, key: &str, board: Arc<Board>, archive: Arc<AgentArchive>) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.boards
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_owned(), Kept { board, archive });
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

    /// The lock that runs the exports of a key one at a time.
    pub fn export_lock(&self, key: &str) -> Arc<Mutex<()>> {
        let mut locks = self
            .export_locks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(locks.entry(key.to_owned()).or_default())
    }

    /// Clears the docs of a key and forgets what it last exported, under its export lock, so
    /// the next export is a full replace.
    pub fn reset_key(&self, key: &str) -> Result<(), StoreError> {
        let lock = self.export_lock(key);
        let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
        drop(self.take_cache(key));
        self.opts.db.docs().clear(key)
    }

    /// Forgets what a key last exported, under its export lock, so its next export builds every
    /// doc again. A resync asks for that: what the docs read beyond the board (a launcher's last
    /// play, the clock) may have moved while the board did not.
    pub fn forget_key(&self, key: &str) {
        let lock = self.export_lock(key);
        let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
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
