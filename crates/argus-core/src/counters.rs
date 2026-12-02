//! Process-wide work counters, read on `/api/health/counters`. Each is one relaxed atomic, so
//! counting costs a single add and takes no lock. They only ever grow; read two snapshots and
//! subtract to get a rate. The snapshot also carries the live heap figures of `heap`; reading
//! it restarts the heap peak.

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value, json};

/// What is counted.
#[derive(Debug, Clone, Copy)]
pub enum Counter {
    /// Board exports run by the sync service.
    Exports,
    /// Bytes of board JSON the exporter parsed.
    ExportBytesParsed,
    /// Documents built by exports.
    DocsBuilt,
    /// Documents an export actually wrote (changed or removed).
    DocsWritten,
    /// Deep copies of a whole board made to hand out or to keep.
    BoardClones,
    /// Board files read from disk by the exporter.
    ExporterReads,
    /// Board files read and parsed from disk by anything else.
    BoardFileReads,
    /// Bytes of board JSON parsed outside the exporter.
    BoardFileBytes,
    /// Exports skipped because the board equals the one last exported.
    ExportsSkipped,
    /// Documents an export passed to the store after the per-document diff.
    DocsDiffed,
    /// Collections an export rebuilt from the board.
    CollsRebuilt,
    /// Collections an export kept from the last one because their inputs did not change.
    CollsReused,
    /// Native window-manager checks made by the process responder (no child started).
    NativeResponder,
    /// Board file reads the exporter did not parse: the text was the one the last export of the
    /// key was parsed from, so that board was exported again.
    ExportsUnparsed,
    /// Periodic accounts drift scans skipped because their inputs were unchanged.
    DriftScansSkipped,
    /// Board commits the truth service made.
    TruthCommits,
    /// Board files the truth service imported.
    TruthImports,
    /// Imports or flushes that found the file changed behind the truth and merged.
    TruthConflicts,
    /// Board files the truth service wrote.
    BoardFlushes,
    /// `coord` calls the server ran for a client (`POST /api/coord/run`).
    CoordServed,
    /// Microseconds spent inside those calls.
    CoordServedMicros,
}

const NAMES: [&str; 21] = [
    "exports",
    "exportBytesParsed",
    "docsBuilt",
    "docsWritten",
    "boardClones",
    "exporterReads",
    "boardFileReads",
    "boardFileBytes",
    "exportsSkipped",
    "docsDiffed",
    "collsRebuilt",
    "collsReused",
    "nativeResponder",
    "exportsUnparsed",
    "driftScansSkipped",
    "truthCommits",
    "truthImports",
    "truthConflicts",
    "boardFlushes",
    "coordServed",
    "coordServedMicros",
];

static VALUES: [AtomicU64; NAMES.len()] = [const { AtomicU64::new(0) }; NAMES.len()];

/// Adds one.
pub fn bump(counter: Counter) {
    add(counter, 1);
}

/// Adds `n`.
pub fn add(counter: Counter, n: u64) {
    VALUES[counter as usize].fetch_add(n, Ordering::Relaxed);
}

/// The current value of a counter.
#[must_use]
pub fn get(counter: Counter) -> u64 {
    VALUES[counter as usize].load(Ordering::Relaxed)
}

/// Every counter by name, as one JSON object.
#[must_use]
pub fn snapshot() -> Value {
    let mut out = Map::new();
    for (name, value) in NAMES.iter().zip(&VALUES) {
        out.insert((*name).to_owned(), json!(value.load(Ordering::Relaxed)));
    }
    let (live, peak, allocs) = crate::heap::take();
    out.insert("heapLiveMb".to_owned(), json!(megabytes(live)));
    out.insert("heapPeakMb".to_owned(), json!(megabytes(peak)));
    out.insert("heapAllocs".to_owned(), json!(allocs));
    let (trims, trim_ms) = crate::heap::trims();
    out.insert("heapTrims".to_owned(), json!(trims));
    out.insert("heapTrimMs".to_owned(), json!(trim_ms));
    out.insert("heapScopes".to_owned(), scopes_json());
    Value::Object(out)
}

fn scopes_json() -> Value {
    let scopes = crate::heap::scopes();
    let mut out = Map::new();
    for (name, s) in &scopes {
        out.insert(
            (*name).to_owned(),
            json!({
                "runs": s.runs,
                "lastPeakMb": megabytes(s.last_peak),
                "maxPeakMb": megabytes(s.max_peak),
                "lastKeptMb": megabytes(s.last_kept),
            }),
        );
    }
    Value::Object(out)
}

#[allow(clippy::cast_precision_loss)] // a figure for people, one decimal is plenty
fn megabytes(bytes: u64) -> f64 {
    (bytes as f64 / 1_048_576.0 * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bump_shows_in_the_snapshot() {
        let before = get(Counter::NativeResponder);
        bump(Counter::NativeResponder);
        add(Counter::NativeResponder, 2);
        assert!(get(Counter::NativeResponder) >= before + 3);
        assert!(snapshot()["nativeResponder"].as_u64().unwrap() >= before + 3);
    }
}
