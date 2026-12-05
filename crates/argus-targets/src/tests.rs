// test-tag: critical
//! The prune rule on temporary folders: idle, busy, over the cap, not a cargo target, and a link on the way.

use std::fs;
use std::io;
use std::path::Path;

use argus_cache::{Place, PlaceKind};
use argus_core::clock::now_ms;
use argus_worktrees::{Entry, Fs, RealFs, Stat};
use filetime::{FileTime, set_file_mtime};

use crate::{Action, Options, inspect, prune};

const DAY_SECS: i64 = 86_400;
const WATCHED: [&str; 5] = [
    "",
    "debug",
    "debug/deps",
    "debug/.fingerprint",
    "debug/incremental",
];

fn opts(max_bytes: u64) -> Options {
    Options {
        idle_days: 3,
        max_bytes,
        quiet_minutes: 30,
    }
}

fn cargo_place(dir: &Path, name: &str, deps: usize, incremental: usize) -> Place {
    let root = dir.join(name);
    let debug = root.join("target/debug");
    for folder in ["deps", ".fingerprint", "incremental"] {
        fs::create_dir_all(debug.join(folder)).expect("folder");
    }
    fs::write(root.join("Cargo.toml"), "[workspace]").expect("manifest");
    fs::write(root.join("target/CACHEDIR.TAG"), "sig").expect("tag");
    fs::write(debug.join("deps/a.rlib"), vec![0u8; deps]).expect("deps file");
    fs::write(debug.join("incremental/b"), vec![0u8; incremental]).expect("incremental file");
    Place {
        label: name.to_owned(),
        kind: PlaceKind::Project,
        root: root.display().to_string(),
    }
}

fn age_by_days(place: &Place, days: i64) {
    let then = FileTime::from_unix_time(now_ms() / 1000 - days * DAY_SECS, 0);
    for watched in WATCHED {
        let path = Path::new(&place.root).join("target").join(watched);
        set_file_mtime(path, then).expect("mtime");
    }
}

fn target_of(place: &Place) -> std::path::PathBuf {
    Path::new(&place.root).join("target")
}

#[test]
fn an_idle_target_is_removed_whole() {
    let dir = tempfile::tempdir().expect("temp dir");
    let place = cargo_place(dir.path(), "idle", 50, 50);
    age_by_days(&place, 10);
    let out = prune(
        &RealFs,
        std::slice::from_ref(&place),
        &opts(1 << 30),
        now_ms(),
    );
    assert_eq!(out.done.len(), 1);
    assert_eq!(out.done[0].action, Action::RemoveWhole);
    assert_eq!(out.freed_bytes, 103);
    assert!(!target_of(&place).exists());
    assert!(Path::new(&place.root).join("Cargo.toml").exists());
}

#[test]
fn a_target_changed_a_minute_ago_is_busy_and_untouched() {
    let dir = tempfile::tempdir().expect("temp dir");
    let place = cargo_place(dir.path(), "busy", 50, 50);
    let out = prune(&RealFs, std::slice::from_ref(&place), &opts(1), now_ms());
    assert_eq!(out.done[0].action, Action::Busy);
    assert_eq!(out.freed_bytes, 0);
    assert!(out.is_quiet());
    assert!(target_of(&place).join("debug/incremental/b").exists());
}

#[test]
fn a_target_over_the_cap_loses_its_incremental_folders_first() {
    let dir = tempfile::tempdir().expect("temp dir");
    let place = cargo_place(dir.path(), "big", 80, 80);
    age_by_days(&place, 1);
    let out = prune(&RealFs, std::slice::from_ref(&place), &opts(100), now_ms());
    assert_eq!(out.done[0].action, Action::TrimIncremental);
    assert_eq!(out.freed_bytes, 80);
    assert!(!target_of(&place).join("debug/incremental").exists());
    assert!(target_of(&place).join("debug/deps/a.rlib").exists());
}

#[test]
fn a_target_still_over_the_cap_after_the_trim_is_removed_whole() {
    let dir = tempfile::tempdir().expect("temp dir");
    let place = cargo_place(dir.path(), "huge", 150, 80);
    age_by_days(&place, 1);
    let out = prune(&RealFs, std::slice::from_ref(&place), &opts(100), now_ms());
    assert_eq!(out.done[0].action, Action::RemoveWhole);
    assert!(!target_of(&place).exists());
}

#[test]
fn a_settled_target_under_the_cap_is_kept() {
    let dir = tempfile::tempdir().expect("temp dir");
    let place = cargo_place(dir.path(), "small", 10, 10);
    age_by_days(&place, 1);
    let out = prune(
        &RealFs,
        std::slice::from_ref(&place),
        &opts(1 << 30),
        now_ms(),
    );
    assert_eq!(out.done[0].action, Action::Keep);
    assert!(out.is_quiet());
    let info = inspect(&RealFs, &place, &opts(5), now_ms()).expect("info");
    assert_eq!(info.next, Action::TrimIncremental);
}

#[test]
fn a_folder_without_cargo_toml_or_without_the_tag_is_left_alone() {
    let dir = tempfile::tempdir().expect("temp dir");
    let no_manifest = cargo_place(dir.path(), "no-manifest", 5, 5);
    fs::remove_file(Path::new(&no_manifest.root).join("Cargo.toml")).expect("remove");
    let no_tag = cargo_place(dir.path(), "no-tag", 5, 5);
    fs::remove_file(target_of(&no_tag).join("CACHEDIR.TAG")).expect("remove");
    age_by_days(&no_manifest, 10);
    age_by_days(&no_tag, 10);
    let out = prune(
        &RealFs,
        &[no_manifest.clone(), no_tag.clone()],
        &opts(1),
        now_ms(),
    );
    assert_eq!(out.done.len(), 0);
    assert!(target_of(&no_manifest).exists());
    assert!(target_of(&no_tag).exists());
}

/// The real file system that reports one path, by its ending, as a link.
struct LinkAt(&'static str);

impl LinkAt {
    fn is_it(&self, path: &str) -> bool {
        path.replace('\\', "/").ends_with(self.0)
    }
}

impl Fs for LinkAt {
    fn exists(&self, path: &str) -> bool {
        RealFs.exists(path)
    }
    fn is_dir(&self, path: &str) -> bool {
        RealFs.is_dir(path)
    }
    fn dirs(&self, path: &str) -> io::Result<Vec<String>> {
        RealFs.dirs(path)
    }
    fn mtime_ms(&self, path: &str) -> Option<i64> {
        RealFs.mtime_ms(path)
    }
    fn lstat(&self, path: &str) -> io::Result<Stat> {
        let mut stat = RealFs.lstat(path)?;
        stat.is_link = stat.is_link || self.is_it(path);
        Ok(stat)
    }
    fn read_dir(&self, path: &str) -> io::Result<Vec<Entry>> {
        let mut entries = RealFs.read_dir(path)?;
        for entry in &mut entries {
            entry.is_link = entry.is_link || self.is_it(&format!("{path}/{}", entry.name));
        }
        Ok(entries)
    }
    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        RealFs.rename(from, to)
    }
    fn remove_file(&self, path: &str) -> io::Result<()> {
        RealFs.remove_file(path)
    }
    fn remove_dir(&self, path: &str) -> io::Result<()> {
        RealFs.remove_dir(path)
    }
}

#[test]
fn a_target_that_is_a_link_is_never_touched() {
    let dir = tempfile::tempdir().expect("temp dir");
    let place = cargo_place(dir.path(), "linked", 5, 5);
    age_by_days(&place, 10);
    let out = prune(
        &LinkAt("linked/target"),
        std::slice::from_ref(&place),
        &opts(1),
        now_ms(),
    );
    assert_eq!(out.done.len(), 0);
    assert!(target_of(&place).join("debug/deps/a.rlib").exists());
}

#[test]
fn an_incremental_folder_that_is_a_link_is_not_followed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let place = cargo_place(dir.path(), "inc-link", 80, 80);
    age_by_days(&place, 1);
    let out = prune(
        &LinkAt("debug/incremental"),
        std::slice::from_ref(&place),
        &opts(100),
        now_ms(),
    );
    assert_eq!(out.done[0].action, Action::Keep);
    assert!(target_of(&place).join("debug/incremental/b").exists());
}
