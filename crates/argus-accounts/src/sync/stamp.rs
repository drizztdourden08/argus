//! A cheap fingerprint of everything a drift scan reads, taken from file metadata only. When it
//! is the same as the one of the last scan, the scan would find the same drift, so it can be
//! skipped. A file's contents are never read, and no file list is kept: the entries are hashed
//! as they are walked.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::Path;

use crate::catalog::read::{file_names, sessions_dir, sub_dirs};
use crate::sidebar::store::store_dir;
use crate::types::Account;

/// The fingerprint of the inputs of a drift scan: every file of each scope folder under the
/// Desktop `claude-code-sessions` (name, length, modified time), the same for the sidebar store
/// folder, the transcript paths under `projects` (paths only, since an active transcript grows
/// all the time) and the accounts (key and Desktop account and org).
#[must_use]
pub fn inputs_stamp(app: &Path, projects: &Path, accounts: &[Account]) -> u64 {
    let mut hasher = DefaultHasher::new();
    hash_accounts(&mut hasher, accounts);
    hash_scopes(&mut hasher, &sessions_dir(app));
    hash_files(&mut hasher, &store_dir(app));
    hash_transcripts(&mut hasher, projects);
    hasher.finish()
}

fn hash_accounts(hasher: &mut DefaultHasher, accounts: &[Account]) {
    for account in accounts {
        account.key.hash(hasher);
        account.desktop_account.hash(hasher);
        account.desktop_org.hash(hasher);
    }
}

/// Every file of every `<account>\<org>` folder under `root`.
fn hash_scopes(hasher: &mut DefaultHasher, root: &Path) {
    for account in sub_dirs(root).unwrap_or_default() {
        for org in sub_dirs(&root.join(&account)).unwrap_or_default() {
            (&account, &org).hash(hasher);
            hash_files(hasher, &root.join(&account).join(&org));
        }
    }
}

/// The name, length and modified time of each file directly in `dir`.
fn hash_files(hasher: &mut DefaultHasher, dir: &Path) {
    for name in file_names(dir).unwrap_or_default() {
        name.hash(hasher);
        if let Ok(meta) = fs::metadata(dir.join(&name)) {
            meta.len().hash(hasher);
            meta.modified().ok().hash(hasher);
        }
    }
}

/// The path of each `.jsonl` transcript in a project folder of `projects`.
fn hash_transcripts(hasher: &mut DefaultHasher, projects: &Path) {
    for project in sub_dirs(projects).unwrap_or_default() {
        for name in file_names(&projects.join(&project)).unwrap_or_default() {
            if name.ends_with(".jsonl") {
                (&project, &name).hash(hasher);
            }
        }
    }
}

// test-tag: critical
#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::catalog::fixtures::{Fixture, record, scope, session_id};
    use crate::fixtures::account;

    fn stamp(fx: &Fixture) -> u64 {
        let accounts = [account("a")];
        inputs_stamp(fx.root(), &fx.root().join("projects"), &accounts)
    }

    fn record_path(fx: &Fixture, n: u32) -> PathBuf {
        let name = format!("{}.json", session_id(n));
        fx.root()
            .join("claude-code-sessions/a1/o1")
            .join(name)
    }

    fn with_one_record() -> Fixture {
        let fx = Fixture::new();
        fx.put(&scope("a1", "o1"), 1, &record(1, 100));
        fx
    }

    #[test]
    fn it_stays_the_same_when_nothing_changed() {
        let fx = with_one_record();
        assert_eq!(stamp(&fx), stamp(&fx));
    }

    #[test]
    fn a_longer_record_changes_it() {
        let fx = with_one_record();
        let before = stamp(&fx);
        let mut longer = record(1, 100);
        longer["title"] = serde_json::json!("a much longer title than before");
        fx.put(&scope("a1", "o1"), 1, &longer);
        assert_ne!(stamp(&fx), before);
    }

    #[test]
    fn a_new_modified_time_changes_it() {
        let fx = with_one_record();
        let before = stamp(&fx);
        let file = File::options()
            .write(true)
            .open(record_path(&fx, 1))
            .unwrap();
        file.set_modified(SystemTime::now() + Duration::from_secs(3600))
            .unwrap();
        assert_ne!(stamp(&fx), before);
    }

    #[test]
    fn an_added_or_removed_file_changes_it() {
        let fx = with_one_record();
        let before = stamp(&fx);
        fx.tombstone(&scope("a1", "o1"), 2);
        let added = stamp(&fx);
        assert_ne!(added, before);
        fs::remove_file(record_path(&fx, 1)).unwrap();
        assert_ne!(stamp(&fx), added);
    }

    #[test]
    fn a_sidebar_store_file_changes_it() {
        let fx = with_one_record();
        let before = stamp(&fx);
        let dir = fx.root().join("Local Storage/leveldb");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("000003.log"), b"x").unwrap();
        assert_ne!(stamp(&fx), before);
    }

    #[test]
    fn a_new_transcript_path_changes_it_but_its_growth_does_not() {
        let fx = with_one_record();
        let before = stamp(&fx);
        fx.transcript(1);
        let added = stamp(&fx);
        assert_ne!(added, before);
        fx.transcript_in(1, "project-a");
        let path = fx
            .root()
            .join("projects/project-a")
            .join(format!("{}.jsonl", crate::catalog::fixtures::cli_id(1)));
        fs::write(path, b"a longer transcript than it was\n").unwrap();
        assert_eq!(stamp(&fx), added);
    }

    #[test]
    fn another_account_changes_it() {
        let fx = with_one_record();
        let projects = fx.root().join("projects");
        let one = inputs_stamp(fx.root(), &projects, &[account("a")]);
        let other = inputs_stamp(fx.root(), &projects, &[account("b")]);
        assert_ne!(one, other);
    }
}
