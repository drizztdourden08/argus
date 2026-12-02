//! Live heap figures, fed by the counting allocator of the `argus` binary. Each hook is a
//! couple of relaxed atomic ops and never allocates, so the allocator can call it directly.

use std::sync::atomic::{AtomicU64, Ordering};

/// Live bytes, their peak since the last read, and the allocation count.
struct Stats {
    live: AtomicU64,
    peak: AtomicU64,
    allocs: AtomicU64,
    trims: AtomicU64,
    trim_ms: AtomicU64,
}

impl Stats {
    const fn new() -> Self {
        Stats {
            live: AtomicU64::new(0),
            peak: AtomicU64::new(0),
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

    fn take(&self) -> (u64, u64, u64) {
        let live = self.live.load(Ordering::Relaxed);
        let peak = self.peak.swap(live, Ordering::Relaxed).max(live);
        (live, peak, self.allocs.load(Ordering::Relaxed))
    }
}

static HEAP: Stats = Stats::new();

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
