//! When the periodic drift scan can be skipped: the fingerprint of its inputs is the one of the
//! last completed scan, and that scan is less than an hour old. Anything that changes the drift
//! by other means clears the kept fingerprint, so the next tick scans.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// A skipped scan is still redone this often, in case a change left no trace in the fingerprint.
const FULL_EVERY: Duration = Duration::from_secs(3600);

/// The fingerprint of the last completed drift scan and when it ended.
#[derive(Debug, Default)]
pub(crate) struct KeptStamp {
    kept: Mutex<Option<(u64, Instant)>>,
}

impl KeptStamp {
    /// Whether a scan of inputs with `stamp` can be skipped at `now`.
    pub(crate) fn skips(&self, stamp: u64, now: Instant) -> bool {
        let kept = *self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        matches!(kept, Some((last, at)) if last == stamp && now.duration_since(at) < FULL_EVERY)
    }

    /// Keeps the fingerprint of a scan that completed at `now`.
    pub(crate) fn keep(&self, stamp: u64, now: Instant) {
        *self.kept.lock().unwrap_or_else(PoisonError::into_inner) = Some((stamp, now));
    }

    /// Forgets it, so the next periodic scan runs.
    pub(crate) fn clear(&self) {
        *self.kept.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

// test-tag: critical
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_kept_scans() {
        assert!(!KeptStamp::default().skips(7, Instant::now()));
    }

    #[test]
    fn the_same_stamp_within_the_hour_skips() {
        let kept = KeptStamp::default();
        let at = Instant::now();
        kept.keep(7, at);
        assert!(kept.skips(7, at + Duration::from_secs(600)));
    }

    #[test]
    fn a_changed_stamp_scans() {
        let kept = KeptStamp::default();
        let at = Instant::now();
        kept.keep(7, at);
        assert!(!kept.skips(8, at + Duration::from_secs(600)));
    }

    #[test]
    fn a_stamp_over_an_hour_old_scans() {
        let kept = KeptStamp::default();
        let at = Instant::now();
        kept.keep(7, at);
        assert!(!kept.skips(7, at + FULL_EVERY));
    }

    #[test]
    fn a_cleared_stamp_scans() {
        let kept = KeptStamp::default();
        let at = Instant::now();
        kept.keep(7, at);
        kept.clear();
        assert!(!kept.skips(7, at));
    }
}
