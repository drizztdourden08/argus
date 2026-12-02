//! Live heap figures, fed by the counting allocator of the `argus` binary. Each hook is a
//! couple of relaxed atomic ops and never allocates, so the allocator can call it directly.

use std::sync::atomic::{AtomicU64, Ordering};

static LIVE: AtomicU64 = AtomicU64::new(0);
static PEAK: AtomicU64 = AtomicU64::new(0);
static ALLOCS: AtomicU64 = AtomicU64::new(0);

/// A block of `size` bytes was allocated.
pub fn record_alloc(size: usize) {
    ALLOCS.fetch_add(1, Ordering::Relaxed);
    grow(size as u64);
}

/// A block of `size` bytes was freed.
pub fn record_dealloc(size: usize) {
    LIVE.fetch_sub(size as u64, Ordering::Relaxed);
}

/// A block went from `old` to `new` bytes.
pub fn record_realloc(old: usize, new: usize) {
    if new >= old {
        grow((new - old) as u64);
    } else {
        record_dealloc(old - new);
    }
}

fn grow(by: u64) {
    let live = LIVE.fetch_add(by, Ordering::Relaxed) + by;
    PEAK.fetch_max(live, Ordering::Relaxed);
}

/// Live bytes, the peak since the last call (which restarts the peak at the live figure) and
/// the total allocation count.
#[must_use]
pub fn take() -> (u64, u64, u64) {
    let live = LIVE.load(Ordering::Relaxed);
    let peak = PEAK.swap(live, Ordering::Relaxed).max(live);
    (live, peak, ALLOCS.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_and_peak_follow_the_calls() {
        let _ = take();
        let (base, _, allocs) = take();
        record_alloc(1000);
        record_realloc(1000, 3000);
        record_realloc(3000, 500);
        record_dealloc(100);
        let (live, peak, after) = take();
        assert_eq!(live, base + 400);
        assert_eq!(peak, base + 3000);
        assert_eq!(after, allocs + 1);
        record_dealloc(400);
        let (live, peak, _) = take();
        assert_eq!(live, base);
        assert_eq!(peak, base + 400);
    }
}
