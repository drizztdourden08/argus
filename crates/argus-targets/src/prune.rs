//! The prune: for each place, look at its target folder and delete what the rule says.
//!
//! Every delete goes through `argus_cache::delete_tree` with the place root: the path must be strictly inside it and
//! no folder on the way may be a link.

use argus_cache::{Place, RemoveError, delete_tree};
use argus_core::clock::iso_from_ms;
use argus_worktrees::Fs;

use crate::decide::{Action, Age, action, age};
use crate::target::{Target, find, incremental_dirs, newest_change_ms, size};
use crate::{Done, Options, Outcome};

fn remove_whole(fs: &dyn Fs, target: &Target, before: u64) -> Result<(Action, u64), RemoveError> {
    delete_tree(fs, &target.root, &target.path)?;
    Ok((Action::RemoveWhole, before))
}

/// Deletes every incremental folder, then the whole folder when it is still over the cap.
fn trim(
    fs: &dyn Fs,
    target: &Target,
    before: u64,
    opts: &Options,
) -> Result<(Action, u64), RemoveError> {
    for folder in incremental_dirs(fs, target) {
        delete_tree(fs, &target.root, &folder)?;
    }
    let after = size(fs, target);
    if after > opts.max_bytes {
        return remove_whole(fs, target, before);
    }
    Ok((Action::TrimIncremental, before.saturating_sub(after)))
}

fn act(
    fs: &dyn Fs,
    target: &Target,
    opts: &Options,
    now_ms: i64,
) -> Result<(Action, u64), RemoveError> {
    let still = age(newest_change_ms(fs, target), now_ms, opts);
    if still == Age::Busy {
        return Ok((Action::Busy, 0));
    }
    let bytes = size(fs, target);
    match action(still, bytes, opts) {
        Action::RemoveWhole => remove_whole(fs, target, bytes),
        Action::TrimIncremental => trim(fs, target, bytes, opts),
        other => Ok((other, 0)),
    }
}

fn prune_place(
    fs: &dyn Fs,
    place: &Place,
    opts: &Options,
    now_ms: i64,
) -> Option<Result<Done, String>> {
    let target = find(fs, &place.root)?;
    let result = act(fs, &target, opts, now_ms)
        .map(|(action, freed_bytes)| Done {
            label: place.label.clone(),
            path: target.path.clone(),
            action,
            freed_bytes,
        })
        .map_err(|e| format!("{}: {e}", target.path));
    Some(result)
}

/// Prunes the target folder of every place.
pub fn prune(fs: &dyn Fs, places: &[Place], opts: &Options, now_ms: i64) -> Outcome {
    let mut outcome = Outcome {
        at: iso_from_ms(now_ms),
        ..Outcome::default()
    };
    for result in places
        .iter()
        .filter_map(|place| prune_place(fs, place, opts, now_ms))
    {
        match result {
            Ok(done) => {
                outcome.freed_bytes += done.freed_bytes;
                outcome.done.push(done);
            }
            Err(why) => outcome.failed.push(why),
        }
    }
    outcome
}
