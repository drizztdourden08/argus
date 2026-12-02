//! The boards' side of the scanner: a board that was exported again is judged again (a keep, a
//! request, an answer reach the rows), and changed rules or an agent that ended ask for a scan in a
//! moment (the hygiene step follows every scan).

use std::sync::{Arc, Weak};
use std::time::Duration;

use argus_core::Coll;
use argus_core::ids::PORTFOLIO;
use argus_sync::BoardDelta;
use argus_worktrees::Service as WorktreeService;
use tokio::sync::mpsc::UnboundedSender;

use super::publish::publish;
use crate::Services;
use crate::services::deltas::{Hit, Spec, field_moved, spawn, touches};

/// The collections the judgement reads.
const COLLS: [Coll; 4] = [Coll::Agents, Coll::Entries, Coll::Items, Coll::Threads];

/// The board fields the judgement reads that no doc carries.
const FIELDS: [&str; 4] = [
    "worktreeRules",
    "worktreeKeeps",
    "worktreeAnswers",
    "worktreeLinks",
];

/// A burst of saves of one board is judged once, after this long.
const BURST: Duration = Duration::from_millis(250);

fn relevant(delta: &BoardDelta) -> bool {
    let moved = || FIELDS.iter().any(|f| field_moved(delta, f));
    delta.key != PORTFOLIO && (touches(delta, &COLLS) || moved())
}

fn judge(svc: &Services, service: &WorktreeService, scans: &UnboundedSender<String>, key: &str) {
    let rules = service.rules_changed(key);
    let ended = service.agents_ended(key);
    if rules || ended {
        let _ = scans.send(key.to_owned());
        super::timers::poke();
    }
    publish(svc, service, key);
}

/// Listens to the board exports for as long as the services live. A change of rules or an agent that ended sends the
/// project to `scans`. A lag judges every project again.
pub(super) fn watch(svc: &Arc<Services>, scans: UnboundedSender<String>) {
    let weak: Weak<Services> = Arc::downgrade(svc);
    let spec = Spec {
        relevant,
        window: Some(BURST),
        latest_only: true,
    };
    spawn(svc, spec, move |hit| {
        let Some(svc) = weak.upgrade().filter(|s| !s.stop.is_cancelled()) else {
            return;
        };
        let Some(service) = svc.worktrees.clone() else {
            return;
        };
        match hit {
            Hit::Delta(delta) => judge(&svc, &service, &scans, &delta.key),
            Hit::Lagged => {
                for key in service.deps.store.projects() {
                    judge(&svc, &service, &scans, &key);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::deltas::delta_of;

    #[test]
    fn a_save_outside_its_collections_scans_nothing() {
        assert!(!relevant(&delta_of("alpha", &[Coll::Log, Coll::Meta])));
        assert!(relevant(&delta_of("alpha", &[Coll::Log, Coll::Agents])));
        assert!(!relevant(&delta_of(PORTFOLIO, &[Coll::Agents])));
    }
}
