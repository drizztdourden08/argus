//! Gives freed heap memory back to Windows once a minute. The Rust allocator and the CRT malloc
//! of SQLite both sit on the process heap, which keeps freed pages committed after a peak.
//! A no-op off Windows.

/// Starts the `heap-trim` thread. Never blocks; a thread that cannot start is skipped.
pub fn start() {
    #[cfg(windows)]
    {
        let spawned = std::thread::Builder::new()
            .name("heap-trim".to_owned())
            .spawn(windows::run);
        if let Err(error) = spawned {
            tracing::debug!(%error, "heap-trim thread did not start");
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::ptr::null_mut;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::System::Memory::{
        GetProcessHeap, HeapCompact, HeapOptimizeResources, HeapSetInformation,
    };
    use windows_sys::Win32::System::SystemServices::{
        HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
    };

    const EVERY: Duration = Duration::from_secs(60);

    pub fn run() {
        loop {
            std::thread::sleep(EVERY);
            let began = Instant::now();
            trim();
            let ms = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
            argus_core::heap::record_trim(ms);
        }
    }

    #[allow(unsafe_code)] // two Win32 heap calls with a valid struct and the process heap
    fn trim() {
        let info = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
            Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
            Flags: 0,
        };
        // SAFETY: a null handle means every low-fragmentation heap of the process; `info` is a
        // live struct of the size passed. `GetProcessHeap` has no preconditions.
        let optimized = unsafe {
            HeapSetInformation(
                null_mut(),
                HeapOptimizeResources,
                (&raw const info).cast(),
                size_of::<HEAP_OPTIMIZE_RESOURCES_INFORMATION>(),
            )
        };
        if optimized == 0 {
            tracing::debug!("HeapSetInformation(HeapOptimizeResources) failed");
        }
        // SAFETY: compacting the process heap handle just read, with no flags.
        let largest = unsafe { HeapCompact(GetProcessHeap(), 0) };
        if largest == 0 {
            tracing::debug!("HeapCompact returned 0");
        }
    }
}
