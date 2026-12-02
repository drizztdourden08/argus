//! Whether each transcript is valid, remembered from one scan to the next. A transcript can be
//! hundreds of megabytes, so a file whose length and modified time are the same as when it was
//! last checked is not read again.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

/// What a file looked like when it was checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
}

fn stamp_of(path: &Path) -> Option<Stamp> {
    let meta = fs::metadata(path).ok()?;
    Some(Stamp {
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

/// The validity of transcripts by path, kept for as long as the cache lives.
#[derive(Debug, Default)]
pub struct ValidityCache {
    entries: Mutex<HashMap<PathBuf, (Stamp, bool)>>,
}

impl ValidityCache {
    /// Whether the transcript at `path` is valid: the remembered answer when its length and
    /// modified time are unchanged, else `validate(path)`, which is then remembered. A file
    /// that cannot be examined is always passed to `validate` and never remembered.
    pub fn check(&self, path: &Path, validate: impl FnOnce(&Path) -> bool) -> bool {
        let Some(stamp) = stamp_of(path) else {
            return validate(path);
        };
        if let Some(valid) = self.known(path, stamp) {
            return valid;
        }
        // The stamp is taken before the read, so a file written during the read is read again
        // by the next scan.
        let valid = validate(path);
        self.lock().insert(path.to_path_buf(), (stamp, valid));
        valid
    }

    /// Drops every remembered path that is not in `seen`, so the cache holds only what exists.
    pub fn forget_unseen<'a>(&self, seen: impl Iterator<Item = &'a Path>) {
        let seen: HashSet<&Path> = seen.collect();
        self.lock().retain(|path, _| seen.contains(path.as_path()));
    }

    fn known(&self, path: &Path, stamp: Stamp) -> Option<bool> {
        let entries = self.lock();
        let (was, valid) = entries.get(path)?;
        (*was == stamp).then_some(*valid)
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<PathBuf, (Stamp, bool)>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

// test-tag: critical
#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;
    use std::time::{Duration, SystemTime};

    use tempfile::tempdir;

    use super::ValidityCache;

    /// Checks `path` and says how many times the file was actually read.
    fn reads(cache: &ValidityCache, path: &std::path::Path, answer: bool) -> (bool, u32) {
        let calls = Cell::new(0);
        let valid = cache.check(path, |_| {
            calls.set(calls.get() + 1);
            answer
        });
        (valid, calls.get())
    }

    #[test]
    fn an_unchanged_transcript_is_read_once() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("a.jsonl");
        fs::write(&path, b"one").unwrap();
        let cache = ValidityCache::default();
        assert_eq!(reads(&cache, &path, true), (true, 1));
        assert_eq!(reads(&cache, &path, false), (true, 0));
        assert_eq!(reads(&cache, &path, false), (true, 0));
    }

    #[test]
    fn a_transcript_is_read_again_when_its_length_changes() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("a.jsonl");
        fs::write(&path, b"one").unwrap();
        let cache = ValidityCache::default();
        assert_eq!(reads(&cache, &path, true), (true, 1));
        fs::write(&path, b"three").unwrap();
        assert_eq!(reads(&cache, &path, false), (false, 1));
        assert_eq!(reads(&cache, &path, true), (false, 0));
    }

    #[test]
    fn a_transcript_is_read_again_when_its_modified_time_changes() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("a.jsonl");
        fs::write(&path, b"one").unwrap();
        let cache = ValidityCache::default();
        assert_eq!(reads(&cache, &path, true), (true, 1));
        let later = SystemTime::now() + Duration::from_secs(3600);
        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_modified(later).unwrap();
        drop(file);
        assert_eq!(reads(&cache, &path, false), (false, 1));
    }

    #[test]
    fn a_missing_transcript_is_never_remembered() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("gone.jsonl");
        let cache = ValidityCache::default();
        assert_eq!(reads(&cache, &path, false), (false, 1));
        assert_eq!(reads(&cache, &path, false), (false, 1));
        assert_eq!(cache.entries.lock().unwrap().len(), 0);
    }

    #[test]
    fn paths_that_are_no_longer_seen_are_forgotten() {
        let dir = tempdir().unwrap();
        let (keep, drop_it) = (dir.path().join("keep.jsonl"), dir.path().join("drop.jsonl"));
        fs::write(&keep, b"k").unwrap();
        fs::write(&drop_it, b"d").unwrap();
        let cache = ValidityCache::default();
        reads(&cache, &keep, true);
        reads(&cache, &drop_it, true);
        assert_eq!(cache.entries.lock().unwrap().len(), 2);
        cache.forget_unseen([keep.as_path()].into_iter());
        assert_eq!(cache.entries.lock().unwrap().len(), 1);
        assert_eq!(reads(&cache, &keep, false), (true, 0));
        assert_eq!(reads(&cache, &drop_it, false), (false, 1));
    }
}
