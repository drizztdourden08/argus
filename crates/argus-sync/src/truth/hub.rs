//! What the parts of the truth share: the state, the hot boards, one gate per board, the lock
//! marker, the flusher's door and the listener of conflicts.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use argus_board::Board;
use argus_board::error::BoardError;
use argus_board::store::board_path;
use argus_core::clock::now_ms;
use argus_core::ids::PORTFOLIO;
use argus_store::{BoardState, StoreError};
use sha1::{Digest, Sha1};

use super::TruthEvents;
use super::gate::{Entry, Gate, Stamp, stat};
use super::memory::Memory;
use super::{flush, import, recover};
use crate::state::State;

/// What the flusher is told.
pub(super) enum Msg {
    /// A board has commits the file does not hold.
    Dirty(String),
    /// Stop after the work in hand.
    Stop,
}

/// The shared parts of one truth service.
pub(super) struct Hub {
    pub state: Arc<State>,
    pub memory: Memory,
    pub marker: String,
    entries: Mutex<HashMap<String, Arc<Entry>>>,
    /// Set when the truth stops: a commit from then on flushes before it returns.
    stopping: AtomicBool,
    events: RwLock<Option<Arc<dyn TruthEvents>>>,
    tx: Sender<Msg>,
}

pub(super) fn store_err(e: &StoreError) -> BoardError {
    BoardError::Refused(e.to_string())
}

fn entry_of(state: Option<BoardState>) -> Entry {
    let mut gate = Gate::default();
    let (committed, flushed) = state.map_or((0, 0), |s| {
        if s.exported_mtime > 0 {
            gate.exported = Some(Stamp {
                len: s.exported_len,
                mtime: s.exported_mtime,
            });
        }
        (s.seq, s.exported_seq)
    });
    Entry {
        gate: Mutex::new(gate),
        committed: u64::try_from(committed).unwrap_or(0).into(),
        flushed: u64::try_from(flushed).unwrap_or(0).into(),
    }
}

impl Hub {
    pub(super) fn new(state: Arc<State>) -> (Arc<Hub>, Receiver<Msg>) {
        let (tx, rx) = channel();
        let marker = format!("argus-server {} {}", std::process::id(), now_ms());
        let hub = Hub {
            state,
            memory: Memory::default(),
            marker,
            entries: Mutex::new(HashMap::new()),
            stopping: AtomicBool::new(false),
            events: RwLock::new(None),
            tx,
        };
        (Arc::new(hub), rx)
    }

    pub(super) fn home(&self) -> &Path {
        self.state.coord_home()
    }

    pub(super) fn stop_now(&self) {
        self.stopping.store(true, Ordering::SeqCst);
    }

    pub(super) fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    pub(super) fn sender(&self) -> Sender<Msg> {
        self.tx.clone()
    }

    pub(super) fn set_events(&self, events: Arc<dyn TruthEvents>) {
        *self.events.write().unwrap_or_else(PoisonError::into_inner) = Some(events);
    }

    pub(super) fn report(&self, key: &str, backup: &Path) {
        let events = self.events.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(events) = events.as_ref() {
            events.conflict(key, backup);
        }
    }

    pub(super) fn warn(&self, what: &str, key: &str, err: &dyn std::fmt::Display) {
        self.state.warn(what, key, err);
    }

    /// The state row of a board.
    pub(super) fn stored(&self, key: &str) -> Result<Option<BoardState>, BoardError> {
        self.state
            .opts
            .db
            .read_conn(|c| argus_store::read_state(c, key))
            .map_err(|e| store_err(&e))
    }

    /// The gate of a board, made from its state row the first time.
    pub(super) fn entry(&self, key: &str) -> Result<Arc<Entry>, BoardError> {
        if let Some(entry) = self.known(key) {
            return Ok(entry);
        }
        let made = Arc::new(entry_of(self.stored(key)?));
        let mut map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(Arc::clone(map.entry(key.to_owned()).or_insert(made)))
    }

    fn known(&self, key: &str) -> Option<Arc<Entry>> {
        let map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        map.get(key).cloned()
    }

    fn all(&self) -> Vec<(String, Arc<Entry>)> {
        let map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        map.iter()
            .map(|(k, e)| (k.clone(), Arc::clone(e)))
            .collect()
    }

    /// The board from memory, else from the rows. The caller holds the gate.
    pub(super) fn current(&self, key: &str) -> Result<Option<Arc<Board>>, BoardError> {
        if let Some(board) = self.memory.get(key) {
            return Ok(Some(board));
        }
        let loaded = self
            .state
            .opts
            .db
            .read_conn(|c| argus_store::load(c, key))
            .map_err(|e| store_err(&e))?;
        Ok(loaded.map(|board| {
            let board = Arc::new(board);
            self.memory.put(key, Arc::clone(&board));
            board
        }))
    }

    /// A shared read: the board, after taking in a file that moved since our last write or
    /// import (a hand edit, a Node or CLI write the watcher has not brought in yet). A hot board
    /// whose gate is busy is returned as it is: the commit or flush in hand takes the file in.
    /// Inside a commit of the same board (its closure reading its own board) the gate is not
    /// taken again.
    pub(super) fn read(&self, key: &str) -> Result<Option<Arc<Board>>, BoardError> {
        let entry = self.entry(key)?;
        if entry.held_here() {
            return self.current(key);
        }
        let hot = self.memory.get(key);
        let held = match &hot {
            Some(_) => entry.try_enter(),
            None => Some(entry.enter(key)?),
        };
        let Some(mut gate) = held else {
            return Ok(hot);
        };
        if recover::vanished(self, key, &entry, &mut gate)? {
            return Ok(None);
        }
        let known = match hot {
            Some(board) => Some(board),
            None => self.current(key)?,
        };
        let stamp = stat(self.home(), key);
        if stamp.is_none() || stamp == gate.exported {
            return Ok(known);
        }
        let taken = gate
            .hold(self.home(), key, &self.marker)
            .and_then(|()| import::refresh(self, key, &entry, &mut gate));
        if entry.is_clean() {
            gate.lock = None;
        }
        match (taken, known) {
            (Err(_), Some(board)) => Ok(Some(board)),
            (taken, _) => taken,
        }
    }

    /// One transaction: the rows that changed, and the new sequence number.
    pub(super) fn store(
        &self,
        key: &str,
        before: Option<&Board>,
        after: &Board,
    ) -> Result<u64, BoardError> {
        let seq = self
            .state
            .opts
            .db
            .tx(|tx| argus_store::commit(tx.conn(), key, before, after))
            .map_err(|e| store_err(&e))?;
        Ok(u64::try_from(seq).unwrap_or(0))
    }

    /// Records that the file holds the board as of the current commit.
    pub(super) fn mark_exported(
        &self,
        key: &str,
        stamp: Stamp,
        board: &Board,
    ) -> Result<(), BoardError> {
        let sha = argus_core::config::hex(&Sha1::digest(serde_json::to_vec(board)?));
        self.state
            .opts
            .db
            .tx(|tx| argus_store::mark_exported(tx.conn(), key, stamp.len, stamp.mtime, &sha))
            .map_err(|e| store_err(&e))
    }

    /// The docs mirror and the live events of a board the truth just committed. The portfolio
    /// is exported with its cards and refreshed, as the watcher did on each write of its file.
    pub(super) fn export(&self, key: &str, board: Arc<Board>) {
        let out = if key == PORTFOLIO {
            self.state.export_committed_portfolio(&board)
        } else {
            self.state.export_board(key, board)
        };
        if let Err(e) = out {
            self.warn("board export failed", key, &e);
        }
    }

    /// Drops the hot copy of a board.
    pub(super) fn drop_hot(&self, key: &str) {
        self.memory.remove(key);
    }

    pub(super) fn mark_dirty(&self, key: &str) {
        drop(self.tx.send(Msg::Dirty(key.to_owned())));
    }

    pub(super) fn committed(&self, key: &str) -> Option<u64> {
        let entry = match self.known(key) {
            Some(entry) => entry,
            None => self.entry(key).ok()?,
        };
        let n = entry.committed.load(Ordering::SeqCst);
        (n > 0).then_some(n)
    }

    pub(super) fn is_flushed(&self, key: &str, seq: u64) -> bool {
        self.known(key)
            .is_none_or(|e| e.flushed.load(Ordering::SeqCst) >= seq)
    }

    /// Every board folder, in directory order, then the boards only the truth has yet.
    pub(super) fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = std::fs::read_dir(self.home())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|d| d.file_name().to_str().map(str::to_owned))
            .filter(|k| board_path(self.home(), k).exists())
            .collect();
        for (key, entry) in self.all() {
            if !entry.is_clean() && !keys.contains(&key) {
                keys.push(key);
            }
        }
        keys
    }

    /// The file of a board changed: nothing when it is our last flush, else imported.
    pub(super) fn file_changed(&self, key: &str) -> Result<(), BoardError> {
        let entry = self.entry(key)?;
        let mut gate = entry.enter(key)?;
        let Some(stamp) = stat(self.home(), key) else {
            return Ok(());
        };
        if gate.is_ours(self.home(), key, stamp) {
            return Ok(());
        }
        let imported = gate
            .hold(self.home(), key, &self.marker)
            .and_then(|()| import::refresh(self, key, &entry, &mut gate));
        if entry.is_clean() {
            gate.lock = None;
        }
        imported.map(drop)
    }

    pub(super) fn flush_all(&self) {
        for (key, entry) in self.all() {
            if !entry.is_clean()
                && let Err(e) = flush::flush(self, &key)
            {
                self.warn("board flush failed", &key, &e);
            }
        }
    }

    pub(super) fn release_all(&self) {
        for (_, entry) in self.all() {
            entry
                .gate
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .lock = None;
        }
    }

    /// Drops the boards nobody used for ten minutes, unless a flush is owed.
    pub(super) fn sweep(&self) {
        self.memory
            .evict_idle(|key| self.known(key).is_some_and(|entry| !entry.is_clean()));
    }
}
