//! The board truth: SQLite owns the boards of the coord home, `board.json` is its export. It
//! starts before the sync service (which reads boards through it) and stops after it, flushing
//! every board it still owes.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use argus_notify::{By, Level, Notify, PingRequest};
use argus_store::{ActivityLevel, ActivityLog, NewActivity};
use argus_sync::TruthEvents;

use crate::Services;

const KIND: &str = "board-conflict";

/// Where a merged board is told: the activity log and the owner.
struct Conflicts {
    activity: Arc<ActivityLog>,
    notify: Option<Arc<Notify>>,
}

impl TruthEvents for Conflicts {
    fn conflict(&self, key: &str, backup: &Path) {
        let text = format!(
            "board of {key} changed outside Argus while it held newer changes; both were merged and kept in {}",
            backup.display()
        );
        let mut line = NewActivity::new(KIND, ActivityLevel::Warn, text.clone());
        line.project = Some(key.to_owned());
        self.activity.add(line);
        if let Some(notify) = &self.notify {
            notify.send(PingRequest {
                title: Some("Board merged".to_owned()),
                text,
                level: Level::Ping,
                project: Some(key.to_owned()),
                by: By::Auto,
                ..PingRequest::default()
            });
        }
    }
}

pub(crate) fn start(svc: &Arc<Services>) {
    let Some(sync) = &svc.sync else {
        return;
    };
    argus_sync::on_commit_flag(argus_coord::client::served_guard::set_in_truth_commit);
    svc.coord_ready.store(false, Ordering::SeqCst);
    let truth = sync.start_truth();
    truth.set_events(Arc::new(Conflicts {
        activity: Arc::clone(&svc.activity),
        notify: svc.notify.clone(),
    }));
    svc.coord_ready.store(true, Ordering::SeqCst);
}

pub(crate) fn stop(svc: &Services) {
    if let Some(sync) = &svc.sync {
        svc.coord_ready.store(false, Ordering::SeqCst);
        sync.stop_truth();
    }
}
