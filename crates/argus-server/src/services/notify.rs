//! The notifications to the owner: a [`Notify`] over the table, the live config and the OS toast
//! with the tray balloon behind it. `svc.notifier` is built first, the service needs it. Each
//! project board export asks the service for the automatic pings, and a hard resync of the
//! portfolio scope writes the docs again.

use std::sync::Arc;

use argus_board::Board;
use argus_core::Coll;
use argus_core::clock::{Clock, SystemClock};
use argus_core::ids::PORTFOLIO;
use argus_native::{Notifier, NotifyError, RecordingNotifier, Toast};
use argus_notify::{BoardFacts, Delivery, Notify, Ports, TrayFallback};
use argus_sync::BoardDelta;

use super::deltas::{Hit, Seen, Spec, spawn, touches};
use crate::adapters::activity::ActivityAdapter;
use crate::adapters::notify::{
    BoardNames, DocStream, LiveConfig, NotifyDocs, TrayBalloon, facts_of,
};
use crate::boards::BoardReader;
use crate::{ServeOptions, Services};

/// How the notifications start; the fields after `enabled` choose the toast and are seams for
/// tests. Without `system` no real toast is ever shown.
#[derive(Clone)]
pub struct NotifyOptions {
    /// Run the notifications.
    pub enabled: bool,
    /// Show toasts through the operating system. A shadow run never does.
    pub system: bool,
    /// Another way to show a toast than the system's.
    pub notifier: Option<Arc<dyn Notifier>>,
    /// Another way to show a balloon than the tray's, when a toast fails.
    pub fallback: Option<Arc<dyn TrayFallback>>,
    /// Another clock than the system's, for the limits.
    pub clock: Option<Arc<dyn Clock>>,
}

impl Default for NotifyOptions {
    fn default() -> Self {
        NotifyOptions {
            enabled: true,
            system: false,
            notifier: None,
            fallback: None,
            clock: None,
        }
    }
}

/// A toast that cannot be shown here, so every notification is recorded as `failed`.
struct Refusing(NotifyError);

impl Notifier for Refusing {
    fn show(&self, _toast: &Toast) -> Result<(), NotifyError> {
        Err(self.0.clone())
    }
}

#[cfg(windows)]
fn icon_file(svc: &Services) -> Option<std::path::PathBuf> {
    let file = svc.paths.home.join("argus.ico");
    let same = std::fs::read(&file).is_ok_and(|have| have == argus_native::ARGUS_ICO);
    (same || std::fs::write(&file, argus_native::ARGUS_ICO).is_ok()).then_some(file)
}

#[cfg(windows)]
fn system(svc: &Services) -> Arc<dyn Notifier> {
    let identity = argus_native::Identity::argus(icon_file(svc));
    match argus_native::WindowsNotifier::new(&identity) {
        Ok(notifier) => Arc::new(notifier),
        Err(error) => Arc::new(Refusing(error)),
    }
}

#[cfg(not(windows))]
fn system(_svc: &Services) -> Arc<dyn Notifier> {
    let why = "OS toasts are only built for Windows";
    Arc::new(Refusing(NotifyError::Platform(why.to_owned())))
}

pub(crate) fn build_notifier(svc: &Services, opts: &ServeOptions) -> Option<Arc<dyn Notifier>> {
    let notify = &opts.notify;
    if !notify.enabled {
        return None;
    }
    let real = notify.system && !svc.shadow;
    Some(match &notify.notifier {
        Some(given) => Arc::clone(given),
        None if real => system(svc),
        None => Arc::new(RecordingNotifier::new()),
    })
}

/// The balloon that backs up a toast: the given one, else the tray's when the toast is the
/// system's.
fn fallback_of(svc: &Services, opts: &NotifyOptions) -> Option<Arc<dyn TrayFallback>> {
    let own = opts.notifier.is_none() && opts.system && !svc.shadow;
    opts.fallback
        .clone()
        .or_else(|| own.then(|| Arc::new(TrayBalloon::new(svc.tray.clone())) as _))
}

fn ports(svc: &Services, opts: &NotifyOptions, notifier: Arc<dyn Notifier>) -> Ports {
    Ports {
        store: Arc::new(NotifyDocs::new(Arc::clone(&svc.db))),
        config: Arc::new(LiveConfig::new(
            Arc::clone(&svc.config),
            svc.paths.clone(),
            svc.env_port,
        )),
        clock: opts.clock.clone().unwrap_or_else(|| Arc::new(SystemClock)),
        names: Arc::new(BoardNames::new(svc.boards())),
        activity: Arc::new(ActivityAdapter::of(svc)),
        events: Arc::new(DocStream),
        delivery: Delivery::new(notifier, fallback_of(svc, opts)),
    }
}

pub(crate) fn build(svc: &Services, opts: &ServeOptions) -> Option<Arc<Notify>> {
    let notifier = svc.notifier.clone()?;
    let port = svc.config().port;
    Some(Arc::new(Notify::new(
        ports(svc, &opts.notify, notifier),
        port,
    )))
}

/// The collections the automatic pings read.
const COLLS: [Coll; 3] = [Coll::Entries, Coll::Items, Coll::Threads];

fn relevant(delta: &BoardDelta) -> bool {
    delta.key != PORTFOLIO && touches(delta, &COLLS)
}

/// The facts of a board, with the Overlord's board beside them.
fn facts(boards: &BoardReader, key: &str, board: &Board) -> BoardFacts {
    let overlord = boards.overlord_board();
    facts_of(key, board, overlord.as_deref())
}

/// Calls the ping rules for each export that changed an entry, an item or a thread, in order.
/// The first export of a key it hears of is preceded by the board before it, so the rules have
/// a baseline. A lag reads every key it has seen again.
fn listen(svc: &Services, notify: &Arc<Notify>) {
    let (notify, boards, seen) = (Arc::clone(notify), svc.boards(), Seen::default());
    let spec = Spec {
        relevant,
        window: None,
        latest_only: true,
    };
    spawn(svc, spec, move |hit| match hit {
        Hit::Delta(delta) => {
            if let (true, Some(before)) = (seen.first(&delta.key), &delta.before) {
                drop(notify.on_board(&delta.key, &facts(&boards, &delta.key, before)));
            }
            drop(notify.on_board(&delta.key, &facts(&boards, &delta.key, &delta.board)));
        }
        Hit::Lagged => {
            for key in seen.keys() {
                if let Some(board) = boards.board(&key) {
                    drop(notify.on_board(&key, &facts(&boards, &key, &board)));
                }
            }
        }
    });
}

pub(crate) fn start(svc: &Arc<Services>) {
    let Some(notify) = &svc.notify else {
        return;
    };
    notify.set_port(svc.port());
    notify.set_door(svc.door().cloned());
    notify.set_localhost_door(svc.localhost_door());
    notify.start();
    listen(svc, notify);
    let notify = Arc::clone(notify);
    svc.keep(svc.bus.on_reset(move |e| {
        if e.scope == PORTFOLIO {
            notify.mirror();
        }
    }));
}

pub(crate) fn stop(svc: &Services) {
    if let Some(notify) = &svc.notify {
        notify.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::deltas::delta_of;

    #[test]
    fn a_save_outside_its_collections_pings_nothing() {
        assert!(!relevant(&delta_of("alpha", &[Coll::Log, Coll::Meta])));
        assert!(relevant(&delta_of("alpha", &[Coll::Log, Coll::Entries])));
        assert!(!relevant(&delta_of(PORTFOLIO, &[Coll::Entries])));
    }
}
