//! Live heap figures, fed by the counting allocator of the `argus` binary. Each hook is a
//! couple of relaxed atomic ops and never allocates, so the allocator can call it directly.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

/// Live bytes, their peak since the last read, and the allocation count.
struct Stats {
    live: AtomicU64,
    peak: AtomicU64,
    scope_peak: AtomicU64,
    allocs: AtomicU64,
    trims: AtomicU64,
    trim_ms: AtomicU64,
}

impl Stats {
    const fn new() -> Self {
        Stats {
            live: AtomicU64::new(0),
            peak: AtomicU64::new(0),
            scope_peak: AtomicU64::new(0),
            allocs: AtomicU64::new(0),
            trims: AtomicU64::new(0),
            trim_ms: AtomicU64::new(0),
        }
    }

    fn alloc(&self, size: u64) {
        self.allocs.fetch_add(1, Ordering::Relaxed);
        self.grow(size);
    }

    fn dealloc(&self, size: u64) {
        self.live.fetch_sub(size, Ordering::Relaxed);
    }

    fn realloc(&self, old: u64, new: u64) {
        if new >= old {
            self.grow(new - old);
        } else {
            self.dealloc(old - new);
        }
    }

    fn grow(&self, by: u64) {
        let live = self.live.fetch_add(by, Ordering::Relaxed) + by;
        self.peak.fetch_max(live, Ordering::Relaxed);
        self.scope_peak.fetch_max(live, Ordering::Relaxed);
    }

    fn trim(&self, ms: u64) {
        self.trims.fetch_add(1, Ordering::Relaxed);
        self.trim_ms.store(ms, Ordering::Relaxed);
    }

    fn trims(&self) -> (u64, u64) {
        (
            self.trims.load(Ordering::Relaxed),
            self.trim_ms.load(Ordering::Relaxed),
        )
    }

    fn live(&self) -> u64 {
        self.live.load(Ordering::Relaxed)
    }

    /// Restarts the scope peak at the live figure and returns that figure.
    fn begin_scope(&self) -> u64 {
        let live = self.live();
        self.scope_peak.store(live, Ordering::Relaxed);
        live
    }

    /// The growth over `start` at the scope's peak and at its end.
    fn end_scope(&self, start: u64) -> (u64, u64) {
        let end = self.live();
        let peak = self.scope_peak.load(Ordering::Relaxed).max(end);
        (peak.saturating_sub(start), end.saturating_sub(start))
    }

    fn take(&self) -> (u64, u64, u64) {
        let live = self.live.load(Ordering::Relaxed);
        let peak = self.peak.swap(live, Ordering::Relaxed).max(live);
        (live, peak, self.allocs.load(Ordering::Relaxed))
    }
}

static HEAP: Stats = Stats::new();
static SCOPES: Mutex<BTreeMap<&'static str, ScopeStats>> = Mutex::new(BTreeMap::new());

/// What one named job did to the heap, in bytes over its start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScopeStats {
    /// How many times the job ran.
    pub runs: u64,
    /// The highest live figure of the last run, above its start.
    pub last_peak: u64,
    /// The highest live figure of any run, above its start.
    pub max_peak: u64,
    /// What the last run still held at its end, above its start.
    pub last_kept: u64,
}

impl ScopeStats {
    fn record(&mut self, peak: u64, kept: u64) {
        self.runs += 1;
        self.last_peak = peak;
        self.max_peak = self.max_peak.max(peak);
        self.last_kept = kept;
    }
}

/// A block of `size` bytes was allocated.
pub fn record_alloc(size: usize) {
    HEAP.alloc(size as u64);
}

/// A block of `size` bytes was freed.
pub fn record_dealloc(size: usize) {
    HEAP.dealloc(size as u64);
}

/// A block went from `old` to `new` bytes.
pub fn record_realloc(old: usize, new: usize) {
    HEAP.realloc(old as u64, new as u64);
}

/// Live bytes, the peak since the last call (which restarts the peak at the live figure) and
/// the total allocation count.
#[must_use]
pub fn take() -> (u64, u64, u64) {
    HEAP.take()
}

/// Runs `f` and records how far the live heap rose above its start while it ran (the peak) and
/// how much it still held at the end, under `name`. There is one scope peak for the whole
/// process, so scopes that run at the same time blur each other: a figure may include the
/// growth of a job running beside it. The lock is taken here, never in the allocator hooks.
pub fn scope<R>(name: &'static str, f: impl FnOnce() -> R) -> R {
    let start = HEAP.begin_scope();
    let out = f();
    let (peak, kept) = HEAP.end_scope(start);
    SCOPES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(name)
        .or_default()
        .record(peak, kept);
    out
}

/// A copy of the figures of every scope that has run.
#[must_use]
pub fn scopes() -> BTreeMap<&'static str, ScopeStats> {
    SCOPES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// One trim that gave freed memory back to the system took `ms` milliseconds.
pub fn record_trim(ms: u64) {
    HEAP.trim(ms);
}

/// How many trims ran, and how long the last one took in milliseconds.
#[must_use]
pub fn trims() -> (u64, u64) {
    HEAP.trims()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_count_and_keep_the_last_duration() {
        let stats = Stats::new();
        assert_eq!(stats.trims(), (0, 0));
        stats.trim(12);
        stats.trim(5);
        assert_eq!(stats.trims(), (2, 5));
    }

    #[test]
    fn a_scope_reads_its_peak_and_what_it_kept() {
        let stats = Stats::new();
        stats.alloc(1000);
        let start = stats.begin_scope();
        stats.alloc(5000);
        stats.dealloc(4000);
        assert_eq!(stats.end_scope(start), (5000, 1000));
        let mut figures = ScopeStats::default();
        figures.record(5000, 1000);
        figures.record(200, 0);
        assert_eq!(
            figures,
            ScopeStats {
                runs: 2,
                last_peak: 200,
                max_peak: 5000,
                last_kept: 0
            }
        );
    }

    #[test]
    fn a_scope_that_frees_more_than_it_took_keeps_nothing() {
        let stats = Stats::new();
        stats.alloc(3000);
        let start = stats.begin_scope();
        stats.dealloc(2000);
        assert_eq!(stats.end_scope(start), (0, 0));
    }

    #[test]
    fn live_and_peak_follow_the_calls() {
        let stats = Stats::new();
        stats.alloc(1000);
        stats.realloc(1000, 3000);
        stats.realloc(3000, 500);
        stats.dealloc(100);
        assert_eq!(stats.take(), (400, 3000, 1));
        stats.dealloc(400);
        assert_eq!(stats.take(), (0, 400, 1));
    }
}
