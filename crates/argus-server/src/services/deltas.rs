//! The board delta listeners of the services. Each consumer subscribes on its own task, names
//! the changes it cares about, and hears nothing for a save that moved other docs only. A burst
//! is coalesced per key when the consumer asks. A listener that fell behind the channel is told
//! to refresh everything it tracks, so a lag never loses a change.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use argus_core::Coll;
use argus_sync::BoardDelta;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio_util::sync::CancellationToken;

use crate::Services;

/// What a listener is called with.
pub(crate) enum Hit {
    /// A board export that changed something the listener cares about.
    Delta(Arc<BoardDelta>),
    /// The listener missed deltas: refresh every key it tracks.
    Lagged,
}

/// How one listener wants its deltas.
pub(crate) struct Spec {
    /// Whether a delta matters to the listener.
    pub relevant: fn(&BoardDelta) -> bool,
    /// How long to let a burst gather before the listener is called; `None` calls it at once.
    pub window: Option<Duration>,
    /// Keep only the latest delta of each key in a burst.
    pub latest_only: bool,
}

/// Whether the delta set or removed a doc of one of `colls`.
pub(crate) fn touches(delta: &BoardDelta, colls: &[Coll]) -> bool {
    delta
        .changed
        .iter()
        .chain(&delta.removed)
        .any(|(coll, _)| colls.contains(coll))
}

/// Whether `field` of the board is not the same before and after the export. A board with no
/// earlier copy counts as changed.
pub(crate) fn field_moved(delta: &BoardDelta, field: &str) -> bool {
    delta
        .before
        .as_ref()
        .is_none_or(|before| before[field] != delta.board[field])
}

/// The keys a listener has been told of, so it can seed itself from `before` on the first.
#[derive(Default)]
pub(crate) struct Seen(Mutex<HashSet<String>>);

impl Seen {
    /// Whether this is the first time `key` is asked about.
    pub(crate) fn first(&self, key: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_owned())
    }

    /// The keys asked about so far.
    pub(crate) fn keys(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }
}

#[derive(Default)]
struct Batch {
    deltas: Vec<Arc<BoardDelta>>,
    lagged: bool,
}

impl Batch {
    fn add(&mut self, delta: Arc<BoardDelta>, spec: &Spec) {
        if !(spec.relevant)(&delta) {
            return;
        }
        if spec.latest_only {
            self.deltas.retain(|d| d.key != delta.key);
        }
        self.deltas.push(delta);
    }

    fn quiet(&self) -> bool {
        self.deltas.is_empty() && !self.lagged
    }
}

/// Waits for the next delta, then takes the ones already queued. `None` when the channel closed.
async fn gather(rx: &mut Receiver<Arc<BoardDelta>>, spec: &Spec) -> Option<Batch> {
    let mut batch = Batch::default();
    match rx.recv().await {
        Ok(delta) => batch.add(delta, spec),
        Err(RecvError::Lagged(_)) => batch.lagged = true,
        Err(RecvError::Closed) => return None,
    }
    if let Some(window) = spec.window {
        tokio::time::sleep(window).await;
    }
    loop {
        match rx.try_recv() {
            Ok(delta) => batch.add(delta, spec),
            Err(TryRecvError::Lagged(_)) => batch.lagged = true,
            Err(TryRecvError::Empty | TryRecvError::Closed) => return Some(batch),
        }
    }
}

async fn run<H>(
    mut rx: Receiver<Arc<BoardDelta>>,
    spec: Spec,
    stop: CancellationToken,
    handle: Arc<H>,
) where
    H: Fn(Hit) + Send + Sync + 'static,
{
    loop {
        let next = tokio::select! {
            () = stop.cancelled() => return,
            batch = gather(&mut rx, &spec) => batch,
        };
        let Some(batch) = next else {
            return;
        };
        if batch.quiet() {
            continue;
        }
        let call = Arc::clone(&handle);
        let done = tokio::task::spawn_blocking(move || {
            if batch.lagged {
                call(Hit::Lagged);
            }
            for delta in batch.deltas {
                call(Hit::Delta(delta));
            }
        });
        if done.await.is_err() {
            return;
        }
    }
}

/// Starts a task that calls `handle` on a blocking thread for each delta that matters, in order.
/// It ends when the services stop or the channel closes. Nothing starts without the sync service.
pub(crate) fn spawn<H>(svc: &Services, spec: Spec, handle: H)
where
    H: Fn(Hit) + Send + Sync + 'static,
{
    let Some(sync) = &svc.sync else {
        return;
    };
    let rx = sync.subscribe_deltas();
    tokio::spawn(run(rx, spec, svc.stop.clone(), Arc::new(handle)));
}

#[cfg(test)]
pub(crate) fn delta_of(key: &str, changed: &[Coll]) -> BoardDelta {
    BoardDelta {
        key: key.to_owned(),
        seq: 1,
        changed: changed.iter().map(|c| (*c, "x".to_owned())).collect(),
        removed: Vec::new(),
        board: Arc::new(serde_json::json!({})),
        before: Some(Arc::new(serde_json::json!({}))),
    }
}
