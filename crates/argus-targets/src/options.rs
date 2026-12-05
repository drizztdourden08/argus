//! The three limits of a prune.

const GB: u64 = 1024 * 1024 * 1024;

/// When a target folder is busy, idle or too big.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// A folder unchanged for this many days is deleted whole.
    pub idle_days: u32,
    /// A folder over this many bytes loses its incremental folders, then everything.
    pub max_bytes: u64,
    /// A folder changed within this many minutes is being built in and is left alone.
    pub quiet_minutes: u32,
}

impl Options {
    /// A cap of whole gigabytes in bytes.
    pub fn bytes_of_gb(gigabytes: u64) -> u64 {
        gigabytes.saturating_mul(GB)
    }
}

impl Default for Options {
    fn default() -> Self {
        Options {
            idle_days: 3,
            max_bytes: Options::bytes_of_gb(20),
            quiet_minutes: 30,
        }
    }
}
