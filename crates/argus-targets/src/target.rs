//! Finding the target folder of a place and reading its facts.

use argus_cache::tree_size;
use argus_worktrees::{Fs, clean_path};

const WATCHED: [&str; 3] = ["deps", ".fingerprint", "incremental"];

/// The target folder of a place that holds cargo's own marker.
pub struct Target {
    /// The place root, forward slashes.
    pub root: String,
    /// `<root>/target`.
    pub path: String,
}

pub fn join(base: &str, child: &str) -> String {
    format!("{}/{child}", base.trim_end_matches('/'))
}

/// The folder of `root` when it is a cargo target: a real folder (never a link) next to a `Cargo.toml`, with a
/// `CACHEDIR.TAG` in it.
pub fn find(fs: &dyn Fs, root: &str) -> Option<Target> {
    let root = clean_path(root);
    let path = join(&root, "target");
    let real = fs.lstat(&path).is_ok_and(|s| s.is_dir && !s.is_link);
    let cargo = fs.exists(&join(&root, "Cargo.toml"));
    let tagged = fs.exists(&join(&path, "CACHEDIR.TAG"));
    (real && cargo && tagged).then_some(Target { root, path })
}

/// The profile folders (`debug`, `release`...) directly under the target folder; a link is none.
fn profiles(fs: &dyn Fs, target: &Target) -> Vec<String> {
    let mut found: Vec<String> = fs
        .read_dir(&target.path)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.is_dir && !e.is_link)
        .map(|e| join(&target.path, &e.name))
        .collect();
    found.sort();
    found
}

/// The `incremental` folder of every profile that has one.
pub fn incremental_dirs(fs: &dyn Fs, target: &Target) -> Vec<String> {
    profiles(fs, target)
        .into_iter()
        .map(|profile| join(&profile, "incremental"))
        .filter(|p| fs.lstat(p).is_ok_and(|s| s.is_dir && !s.is_link))
        .collect()
}

fn watched(fs: &dyn Fs, target: &Target) -> Vec<String> {
    let mut paths = vec![target.path.clone()];
    for profile in profiles(fs, target) {
        paths.extend(WATCHED.iter().map(|name| join(&profile, name)));
        paths.push(profile);
    }
    paths
}

/// The latest change among the folder, its profiles and their `deps`, `.fingerprint` and `incremental`.
pub fn newest_change_ms(fs: &dyn Fs, target: &Target) -> Option<i64> {
    watched(fs, target)
        .iter()
        .filter_map(|p| fs.lstat(p).ok().and_then(|s| s.mtime_ms))
        .max()
}

/// The bytes of the files in the folder; a link counts for nothing.
pub fn size(fs: &dyn Fs, target: &Target) -> u64 {
    tree_size(fs, &target.path)
}
