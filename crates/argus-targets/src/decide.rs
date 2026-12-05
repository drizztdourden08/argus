//! What to do with a target folder: the rule, with no disk in it.

use crate::Options;
use serde::Serialize;

const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 24 * 60 * MINUTE_MS;

/// How long a folder has been still.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Age {
    /// Changed within the quiet minutes, or its time is unknown: a build may be writing.
    Busy,
    /// Unchanged for more than the idle days.
    Idle,
    /// Neither.
    Settled,
}

/// What a prune does, or did, to one folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Busy,
    RemoveWhole,
    TrimIncremental,
    Keep,
}

/// The age of a folder whose watched paths last changed at `newest_ms`.
pub fn age(newest_ms: Option<i64>, now_ms: i64, opts: &Options) -> Age {
    let Some(newest) = newest_ms else {
        return Age::Busy;
    };
    let still = now_ms.saturating_sub(newest);
    if still < i64::from(opts.quiet_minutes) * MINUTE_MS {
        Age::Busy
    } else if still > i64::from(opts.idle_days) * DAY_MS {
        Age::Idle
    } else {
        Age::Settled
    }
}

/// What the next prune does to a folder of `size_bytes` with this age.
pub fn action(age: Age, size_bytes: u64, opts: &Options) -> Action {
    match age {
        Age::Busy => Action::Busy,
        Age::Idle => Action::RemoveWhole,
        Age::Settled if size_bytes > opts.max_bytes => Action::TrimIncremental,
        Age::Settled => Action::Keep,
    }
}
