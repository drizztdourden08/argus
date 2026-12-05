//! `config.cargoTargets`: when a target folder is idle, too big or busy, and when the first prune runs.

use argus_targets::Options;
use serde_json::Value;

use crate::Services;

const START_DELAY_MS: u64 = 60_000;

fn setting(svc: &Services) -> Value {
    svc.config()
        .extra
        .get("cargoTargets")
        .cloned()
        .unwrap_or(Value::Null)
}

fn whole(setting: &Value, key: &str, default: u32) -> u32 {
    setting[key]
        .as_u64()
        .filter(|n| *n >= 1)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(default)
}

/// `idleDays` (3), `maxGb` (20) and `quietMinutes` (30): each a whole number of at least one, else the default.
pub(super) fn options(svc: &Services) -> Options {
    let setting = setting(svc);
    let defaults = Options::default();
    let max_bytes = setting["maxGb"]
        .as_u64()
        .filter(|gb| *gb >= 1)
        .map_or(defaults.max_bytes, Options::bytes_of_gb);
    Options {
        idle_days: whole(&setting, "idleDays", defaults.idle_days),
        max_bytes,
        quiet_minutes: whole(&setting, "quietMinutes", defaults.quiet_minutes),
    }
}

/// `startDelayMs`: how long after the start the first prune waits, so the worktree scan has run.
pub(super) fn start_delay_ms(svc: &Services) -> u64 {
    setting(svc)["startDelayMs"]
        .as_u64()
        .unwrap_or(START_DELAY_MS)
}
