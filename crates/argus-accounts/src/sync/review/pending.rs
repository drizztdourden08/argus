//! The one count of differences: the rows whose default is a change the next sync would make.
//! A row the sync leaves alone (a chat with no transcript, two copies that conflict, an empty
//! folder) is listed in the review but is no difference to count. The review chip, the compare
//! totals and the `drift` doc all come from here.

use super::rows::build_review;
use super::{DiffKind, Row};
use crate::sync::drift::{ByKind, Drift};
use crate::sync::job::Planned;
use crate::types::Account;

/// Whether the next sync would change what the row stands for.
pub(super) fn is_pending(row: &Row) -> bool {
    row.diff.as_ref().is_some_and(|d| d.default != "skip")
}

/// The number of rows the next sync would change.
pub(super) fn pending_count(rows: &[Row]) -> usize {
    rows.iter().filter(|r| is_pending(r)).count()
}

/// The pending rows by the kind of change; each row is one change.
pub(super) fn by_kind(rows: &[Row]) -> ByKind {
    let mut by = ByKind::default();
    for diff in rows
        .iter()
        .filter(|r| is_pending(r))
        .filter_map(|r| r.diff.as_ref())
    {
        match diff.kind {
            DiffKind::ChatMissing | DiffKind::History => by.chat += 1,
            DiffKind::Archive => by.archive += 1,
            DiffKind::Membership => by.membership += 1,
            DiffKind::Thread => by.thread += 1,
            DiffKind::FolderMissing => by.folder += 1,
        }
    }
    by
}

/// The `drift` doc: the pending rows of the accounts' home scopes, as the review lists them.
#[must_use]
pub fn drift_at_home(planned: &Planned, accounts: &[Account]) -> Drift {
    let review = build_review(planned, accounts);
    Drift {
        scanned_at: review.scanned_at,
        total: review.counts.differences,
        by_kind: review.counts.by_kind,
    }
}

// test-tag: critical
#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::sync::review::Diff;

    fn row(kind: DiffKind, default: &str) -> Row {
        Row {
            id: "local_1".to_owned(),
            kind: "chat",
            depth: 1,
            parent_id: None,
            folder_id: None,
            title: "chat".to_owned(),
            cells: BTreeMap::new(),
            diff: Some(Diff {
                kind,
                choices: Vec::new(),
                default: default.to_owned(),
            }),
        }
    }

    #[test]
    fn a_row_the_sync_skips_is_no_difference_and_the_kinds_add_up_to_the_count() {
        let mut same = row(DiffKind::Archive, "skip");
        same.diff = None;
        let rows = vec![
            row(DiffKind::ChatMissing, "copy_to:s"),
            row(DiffKind::ChatMissing, "skip"),
            row(DiffKind::History, "newest"),
            row(DiffKind::History, "skip"),
            row(DiffKind::FolderMissing, "skip"),
            row(DiffKind::Membership, "folder_of:s"),
            same,
        ];
        assert_eq!(pending_count(&rows), 3);
        let by = by_kind(&rows);
        assert_eq!((by.chat, by.membership, by.folder), (2, 1, 0));
    }
}
