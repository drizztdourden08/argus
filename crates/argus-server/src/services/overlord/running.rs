//! The running supervisor of the hosted Overlord: its link, its state and its task, kept so a
//! stop can wait for the end and a start can follow it, and the usage tally of its session.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use argus_overlord::session::state::State;
use argus_overlord::session::supervisor::{Handle, Link};
use argus_overlord::session::usage::Meter;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::keeper::Keeper;
use super::live::StartFault;
use crate::services::side_feed::Feed;

struct Entry {
    link: Link,
    state: watch::Receiver<State>,
    task: Option<JoinHandle<()>>,
}

impl Entry {
    fn running(&self) -> bool {
        self.task.as_ref().is_some_and(|task| !task.is_finished())
    }
}

/// The supervisor of the child, if one was started.
#[derive(Default)]
pub(crate) struct Running {
    entry: Mutex<Option<Entry>>,
    /// Held by a control action from its start to its end, so two never overlap.
    pub(crate) control: tokio::sync::Mutex<()>,
    /// What keeps the child up while a key is saved.
    pub(crate) keeper: Keeper,
    /// The usage of the child's session, kept across restarts; it starts again at a new session id.
    pub(crate) meter: Meter,
    /// Wakes the publisher of the `status` doc: the state, the mode, the key or a rule changed.
    pub(crate) status: Arc<Feed>,
    /// Wakes the publisher of the `queue` and `approvals` docs.
    pub(crate) queue: Arc<Feed>,
}

/// Kicks the status feed at every change of the session state, until the supervisor ends.
fn follow(mut state: watch::Receiver<State>, feed: Arc<Feed>) {
    tokio::spawn(async move {
        while state.changed().await.is_ok() {
            feed.kick();
        }
        feed.kick();
    });
}

impl Running {
    fn entry(&self) -> MutexGuard<'_, Option<Entry>> {
        self.entry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The way in for messages; none before the first start.
    pub(crate) fn link(&self) -> Option<Link> {
        self.entry().as_ref().map(|e| e.link.clone())
    }

    /// True while a supervisor task is up.
    pub(crate) fn up(&self) -> bool {
        self.entry().as_ref().is_some_and(Entry::running)
    }

    /// The state of the session; the default (stopped) when none was started.
    pub(crate) fn state(&self) -> State {
        self.entry()
            .as_ref()
            .map(|e| e.state.borrow().clone())
            .unwrap_or_default()
    }

    /// Keeps the supervisor `begin` starts, unless one already runs.
    ///
    /// # Errors
    /// `StartFault::Running` when a supervisor task is still up.
    pub(crate) fn install(&self, begin: impl FnOnce() -> Handle) -> Result<(), StartFault> {
        let mut slot = self.entry();
        if slot.as_ref().is_some_and(Entry::running) {
            return Err(StartFault::Running);
        }
        let handle = begin();
        follow(handle.state.clone(), Arc::clone(&self.status));
        self.status.kick();
        *slot = Some(Entry {
            link: handle.link,
            state: handle.state,
            task: Some(handle.task),
        });
        Ok(())
    }

    /// Asks the child to stop and hands out the task to wait on. None when nothing runs.
    pub(crate) fn begin_stop(&self) -> Option<JoinHandle<()>> {
        let mut slot = self.entry();
        let entry = slot.as_mut().filter(|e| e.running())?;
        entry.link.stop();
        self.status.kick();
        entry.task.take()
    }

    /// Puts back a task that did not end in time.
    pub(crate) fn return_task(&self, task: JoinHandle<()>) {
        if let Some(entry) = self.entry().as_mut() {
            entry.task = Some(task);
        }
    }

    /// Forgets the ended supervisor.
    pub(crate) fn clear(&self) {
        *self.entry() = None;
        self.status.kick();
        self.queue.kick();
    }
}
