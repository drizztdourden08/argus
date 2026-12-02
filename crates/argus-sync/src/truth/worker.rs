//! The flusher: one thread that writes dirty boards to their files as soon as it is told,
//! merging the commits that landed meanwhile, and drops idle boards from memory.

use std::collections::HashSet;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::flush::flush;
use super::hub::{Hub, Msg};

const SWEEP: Duration = Duration::from_secs(60);
const RETRY: Duration = Duration::from_millis(250);

/// The running flusher.
pub(super) struct Worker {
    tx: Sender<Msg>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl Worker {
    pub(super) fn spawn(hub: Arc<Hub>, rx: Receiver<Msg>) -> Worker {
        let tx = hub.sender();
        let join = thread::spawn(move || run(&hub, &rx));
        Worker {
            tx,
            join: Mutex::new(Some(join)),
        }
    }

    /// Ends the thread once it has written what it was told about.
    pub(super) fn stop(&self) {
        drop(self.tx.send(Msg::Stop));
        let join = self
            .join
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(join) = join {
            drop(join.join());
        }
    }
}

fn run(hub: &Hub, rx: &Receiver<Msg>) {
    loop {
        match rx.recv_timeout(SWEEP) {
            Ok(Msg::Dirty(key)) => {
                let (keys, stop) = gather(rx, key);
                for key in &keys {
                    write(hub, key);
                }
                if stop {
                    return;
                }
            }
            Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => hub.sweep(),
        }
    }
}

/// Everything already waiting, each board once.
fn gather(rx: &Receiver<Msg>, first: String) -> (HashSet<String>, bool) {
    let mut keys = HashSet::from([first]);
    let mut stop = false;
    while let Ok(msg) = rx.try_recv() {
        match msg {
            Msg::Dirty(key) => {
                keys.insert(key);
            }
            Msg::Stop => stop = true,
        }
    }
    (keys, stop)
}

fn write(hub: &Hub, key: &str) {
    if let Err(e) = flush(hub, key) {
        hub.warn("board flush failed", key, &e);
        thread::sleep(RETRY);
        hub.mark_dirty(key);
    }
}
