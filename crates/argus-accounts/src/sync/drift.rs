//! How far the accounts have drifted apart: the counts of a dry-run plan by kind, shown in the
//! `drift` doc of `AccountsState`.

use serde::Serialize;
use serde_json::{Value, json, to_value};

use super::job::{Planned, Scan};
use super::onto::Route;
use super::steps::StepKind;
use crate::catalog::plan::Change;
use crate::sidebar::FolderStep;
use crate::types::Scope;

/// Changes a sync would make, by kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct ByKind {
    /// Chats to copy or bring up to date.
    pub chat: usize,
    /// Archive indexes to rewrite.
    pub archive: usize,
    /// Folders to create.
    pub folder: usize,
    /// Chats to move into a folder, and folder orders to rewrite.
    pub membership: usize,
    /// Sub-thread links to set.
    pub thread: usize,
}

/// The counts of a dry run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Drift {
    /// When the scan ran, epoch milliseconds.
    pub scanned_at: i64,
    /// All changes.
    pub total: usize,
    /// The changes by kind.
    pub by_kind: ByKind,
}

impl Drift {
    /// The `drift` doc.
    #[must_use]
    pub fn to_doc(&self) -> Value {
        to_value(self).unwrap_or_else(|_| json!({}))
    }
}

/// Counts what the plan would change.
#[must_use]
pub fn drift_of(planned: &Planned) -> Drift {
    count(planned, &planned.kinds)
}

/// Counts what a one-way plan would change, leaving out the update of a chat whose target
/// record is newer than the source's: a chat still running on the target moves ahead of the copy.
#[must_use]
pub fn drift_left(planned: &Planned, route: &Route) -> Drift {
    let kinds: Vec<StepKind> = planned
        .kinds
        .iter()
        .zip(&planned.catalog.changes)
        .filter(|(kind, change)| {
            **kind != StepKind::UpdateSession || !is_ahead(&planned.scan, route, change)
        })
        .map(|(kind, _)| *kind)
        .collect();
    count(planned, &kinds)
}

fn is_ahead(scan: &Scan, route: &Route, change: &Change) -> bool {
    let activity = |scope: &Scope| {
        scan.scopes
            .iter()
            .find(|s| s.scope == *scope)
            .and_then(|s| s.chats.get(&change.session_id))
            .and_then(|c| c.record.get("lastActivityAt"))
            .and_then(Value::as_i64)
    };
    match (activity(&route.target), activity(&route.source)) {
        (Some(target), Some(source)) => target > source,
        _ => false,
    }
}

/// Counts the chat steps in `kinds` and every folder step.
fn count(planned: &Planned, kinds: &[StepKind]) -> Drift {
    let mut by = ByKind::default();
    for kind in kinds {
        match kind {
            StepKind::CopySession | StepKind::UpdateSession => by.chat += 1,
            StepKind::Archive => by.archive += 1,
            StepKind::LinkThread => by.thread += 1,
            _ => {}
        }
    }
    for step in &planned.folders.steps {
        match step {
            FolderStep::CreateFolder { .. }
            | FolderStep::RenameFolder { .. }
            | FolderStep::DeleteFolder { .. }
            | FolderStep::SetView { .. } => by.folder += 1,
            FolderStep::AssignChat { .. }
            | FolderStep::ReorderFolder { .. }
            | FolderStep::MoveChat { .. } => by.membership += 1,
        }
    }
    Drift {
        scanned_at: planned.scan.at,
        total: by.chat + by.archive + by.folder + by.membership + by.thread,
        by_kind: by,
    }
}

// test-tag: critical
#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;
    use crate::catalog::plan::{ChangeKind, Plan};
    use crate::sidebar::{FolderPlan, SidebarKeys};
    use crate::sync::job::{Chat, ScopeScan};

    fn scope(name: &str) -> Scope {
        Scope {
            account: name.to_owned(),
            org: "org".to_owned(),
        }
    }

    fn scan_of(scope: Scope, activity: i64) -> ScopeScan {
        let record = json!({"lastActivityAt": activity});
        let chat = Chat {
            title: "chat".to_owned(),
            archived: false,
            focused: activity,
            parent: None,
            sha: None,
            mtime: 0,
            record,
        };
        ScopeScan {
            scope,
            chats: BTreeMap::from([("local_1".to_owned(), chat)]),
            blocked: std::collections::BTreeSet::new(),
            deleted: std::collections::BTreeSet::new(),
            index: Vec::new(),
            index_sha: None,
        }
    }

    fn keys() -> SidebarKeys {
        SidebarKeys {
            code_sections: json!({}),
            group_scopes: json!({}),
            dframe_store: json!({}),
            encodings: [1, 1, 1],
        }
    }

    fn planned(source_at: i64, target_at: i64) -> (Planned, Route) {
        let route = Route {
            source: scope("a"),
            target: scope("b"),
        };
        let change = Change {
            scope: route.target.clone(),
            file: "local_1.json".to_owned(),
            kind: ChangeKind::UpdateSession,
            session_id: "local_1".to_owned(),
            title: "chat".to_owned(),
            before_sha256: None,
            data: json!({}),
        };
        let planned = Planned {
            scan: Scan {
                at: 1,
                scopes: vec![
                    scan_of(route.source.clone(), source_at),
                    scan_of(route.target.clone(), target_at),
                ],
                keys: keys(),
            },
            catalog: Plan {
                changes: vec![change],
                ..Plan::default()
            },
            kinds: vec![StepKind::UpdateSession],
            folders: FolderPlan {
                steps: Vec::new(),
                keys: keys(),
            },
            target: None,
        };
        (planned, route)
    }

    #[test]
    fn an_update_of_a_chat_ahead_on_the_target_is_not_drift() {
        let (planned, route) = planned(10, 20);
        assert_eq!(drift_left(&planned, &route).total, 0);
        assert_eq!(drift_of(&planned).total, 1);
    }

    #[test]
    fn an_update_of_a_chat_behind_on_the_target_is_drift() {
        let (planned, route) = planned(20, 10);
        assert_eq!(drift_left(&planned, &route).total, 1);
    }
}
