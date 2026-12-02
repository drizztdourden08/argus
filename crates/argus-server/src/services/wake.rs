//! The wake engine and its registry: owner posts to wakes, the coalescing windows, the
//! listeners, the registry of who can be woken, the faults and the reminders. A
//! [`WakeService`] over SQLite, the doc store and the boards; its driver sleeps until the next
//! deadline. Other services wake threads through [`super::wake_hook::WakeHook`].

use std::sync::{Arc, Mutex};

use argus_core::Coll;
use argus_core::clock::{Clock, SystemClock};
use argus_core::ids::PORTFOLIO;
use argus_sync::{BoardDelta, SyncService};
use argus_wake::config::WakeConfig;
use argus_wake::service::driver::{self, SharedWake, lock};
use argus_wake::service::{WakeDeps, WakeService};
use argus_wake::source::FileSyncs;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::deltas::{Hit, Seen, Spec, field_moved, spawn, touches};
use crate::adapters::activity::ActivityAdapter;
use crate::adapters::wake::{
    SqlFaultStore, SqlWakeStore, WakeBoards, WakeDocs, WatcherLive, applied_of,
};
use crate::{ServeOptions, Services};

fn deps(svc: &Services, boards: &Arc<WakeBoards>, clock: Arc<dyn Clock>) -> WakeDeps {
    WakeDeps {
        store: Box::new(SqlWakeStore::new(Arc::clone(&svc.db))),
        faults: Box::new(SqlFaultStore::new(Arc::clone(&svc.db))),
        docs: Arc::new(WakeDocs::new(Arc::clone(&svc.db))),
        boards: Arc::clone(boards) as _,
        live: Arc::new(WatcherLive::new(svc.agent_watcher.clone())),
        syncs: Arc::new(FileSyncs::new(svc.paths.coord_home.clone())),
        activity: Some(Arc::new(ActivityAdapter::of(svc))),
        clock,
    }
}

/// Hangs the wake service on the sync service: each applied owner post asks the policy. Hooks
/// that fire after the stop are ignored. The exported boards reach it through [`listen`].
fn link(sync: &SyncService, wake: &SharedWake, stop: &CancellationToken) {
    let (service, stop) = (Arc::clone(wake), stop.clone());
    sync.hooks().on_applied(move |post| {
        if !stop.is_cancelled() {
            lock(&service).on_applied(&applied_of(post));
        }
    });
}

/// The collections whose change the wake service reads. The inbox is not a doc, so a save that
/// only queued or acked a message is seen by its `inbox` field moving (the Meta doc carries the
/// delta then, since every save moves `updatedAt`).
const COLLS: [Coll; 7] = [
    Coll::Threads,
    Coll::Items,
    Coll::Tests,
    Coll::Actions,
    Coll::Agents,
    Coll::Entries,
    Coll::Deps,
];

fn relevant(delta: &BoardDelta) -> bool {
    delta.key != PORTFOLIO && (touches(delta, &COLLS) || field_moved(delta, "inbox"))
}

/// Hands each board export that changed what the wake service reads to the engine, in order, on
/// its own task. The first export of a key it hears of is preceded by the board before it, so
/// the item diff has a baseline. A lag reads every board again.
fn listen(svc: &Services, wake: &SharedWake) {
    let service = Arc::clone(wake);
    let seen = Seen::default();
    let spec = Spec {
        relevant,
        window: None,
        latest_only: false,
    };
    spawn(svc, spec, move |hit| match hit {
        Hit::Delta(delta) => {
            let mut wake = lock(&service);
            if let (true, Some(before)) = (seen.first(&delta.key), &delta.before) {
                wake.on_exported(&delta.key, before);
            }
            wake.on_exported(&delta.key, &delta.board);
        }
        Hit::Lagged => lock(&service).on_missed(),
    });
}

/// Whether the wake service runs, and the seams a test drives it through.
#[derive(Clone)]
pub struct WakeOptions {
    /// Run it; it needs the sync service.
    pub enabled: bool,
    /// Run the driver that ticks the engine on its own deadlines. A test turns it off and
    /// ticks by hand.
    pub timer: bool,
    /// The clock the engine reads; `None` is the wall clock.
    pub clock: Option<Arc<dyn Clock>>,
}

impl Default for WakeOptions {
    fn default() -> Self {
        WakeOptions {
            enabled: true,
            timer: true,
            clock: None,
        }
    }
}

pub(crate) fn build(svc: &Services, opts: &ServeOptions) -> Option<Arc<Mutex<WakeService>>> {
    let sync = svc.sync.as_ref().filter(|_| opts.wake.enabled)?;
    let boards = Arc::new(WakeBoards::new(svc.boards(), svc.overlord()));
    let settings = Value::Object(svc.config().extra);
    let config = WakeConfig::from_json(&settings);
    let clock = opts
        .wake
        .clock
        .clone()
        .unwrap_or_else(|| Arc::new(SystemClock));
    let wake = Arc::new(Mutex::new(WakeService::new(
        deps(svc, &boards, clock),
        &config,
        true,
    )));
    link(sync, &wake, &svc.stop);
    Some(wake)
}

pub(crate) fn start(svc: &Arc<Services>) {
    let Some(wake) = &svc.wake else {
        return;
    };
    lock(wake).start();
    listen(svc, wake);
    if svc.tasks.runs(crate::services::tasks::Timer::Wake) {
        let driver = driver::spawn(Arc::clone(wake));
        let stop = svc.stop.clone();
        tokio::spawn(async move {
            stop.cancelled().await;
            driver.abort();
        });
    }
    let service = Arc::clone(wake);
    svc.keep(svc.bus.on_reset(move |e| lock(&service).on_reset(&e.scope)));
}

pub(crate) fn stop(svc: &Services) {
    if let Some(wake) = &svc.wake {
        lock(wake).stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::deltas::delta_of;

    #[test]
    fn a_save_outside_its_collections_wakes_nothing() {
        assert!(!relevant(&delta_of("alpha", &[Coll::Log, Coll::Meta])));
        assert!(relevant(&delta_of("alpha", &[Coll::Log, Coll::Items])));
        assert!(!relevant(&delta_of(PORTFOLIO, &[Coll::Items])));

        let mut queued = delta_of("alpha", &[Coll::Meta]);
        queued.board = Arc::new(serde_json::json!({"inbox": {"lead": [{"id": "m1"}]}}));
        assert!(relevant(&queued));
    }
}
