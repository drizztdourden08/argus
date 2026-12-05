//! What a prune did.

use crate::Action;
use serde::Serialize;

/// One target folder a prune looked at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Done {
    pub label: String,
    pub path: String,
    /// What was done; `keep` and `busy` mean nothing was.
    pub action: Action,
    pub freed_bytes: u64,
}

impl Done {
    fn deleted_something(&self) -> bool {
        matches!(self.action, Action::RemoveWhole | Action::TrimIncremental)
    }
}

/// The result of one prune.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    /// When it ran, ISO text.
    pub at: String,
    pub done: Vec<Done>,
    pub freed_bytes: u64,
    /// Deletes that failed, with the reason.
    pub failed: Vec<String>,
}

const KB: u64 = 1024;

/// `300 B`, `1.5 KB`, `12.4 MB`, `2.0 GB`.
fn size_text(bytes: u64) -> String {
    for (unit, size) in [("GB", KB * KB * KB), ("MB", KB * KB), ("KB", KB)] {
        if bytes >= size {
            let tenths = bytes.saturating_mul(10) / size;
            return format!("{}.{} {unit}", tenths / 10, tenths % 10);
        }
    }
    format!("{bytes} B")
}

impl Outcome {
    fn count(&self, action: Action) -> usize {
        self.done.iter().filter(|d| d.action == action).count()
    }

    /// Did it delete and fail nothing?
    pub fn is_quiet(&self) -> bool {
        self.failed.is_empty() && !self.done.iter().any(Done::deleted_something)
    }

    /// The activity line: counts and bytes freed.
    pub fn summary(&self) -> String {
        let mut parts = vec![
            format!("{} removed", self.count(Action::RemoveWhole)),
            format!("{} trimmed", self.count(Action::TrimIncremental)),
            format!("{} freed", size_text(self.freed_bytes)),
            format!("{} busy", self.count(Action::Busy)),
        ];
        if !self.failed.is_empty() {
            parts.push(format!("{} failed", self.failed.len()));
        }
        format!("cargo targets pruned: {}", parts.join(", "))
    }
}
