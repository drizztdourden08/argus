//! What the next prune would do, per place.

use argus_cache::Place;
use argus_core::clock::iso_from_ms;
use argus_worktrees::Fs;
use serde::Serialize;

use crate::Options;
use crate::decide::{Action, action, age};
use crate::target::{find, newest_change_ms, size};

/// One target folder as the listing shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub label: String,
    pub path: String,
    pub size_bytes: u64,
    /// The latest change among the watched folders, ISO text; `None` when unknown.
    pub last_change: Option<String>,
    /// What the next prune would do.
    pub next: Action,
}

/// The target folder of a place, when it has one.
pub fn inspect(fs: &dyn Fs, place: &Place, opts: &Options, now_ms: i64) -> Option<Info> {
    let target = find(fs, &place.root)?;
    let newest = newest_change_ms(fs, &target);
    let size_bytes = size(fs, &target);
    Some(Info {
        label: place.label.clone(),
        path: target.path.clone(),
        size_bytes,
        last_change: newest.map(iso_from_ms),
        next: action(age(newest, now_ms, opts), size_bytes, opts),
    })
}
