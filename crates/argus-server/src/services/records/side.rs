//! The records of the local remote as docs of `_portfolio` (I-275): `releases` (one per project,
//! what `GET /api/p/<key>/releases` answers with its `project`), `checks` (one per run, id
//! `<project>:<C-n>`, a row of `GET /api/p/<key>/checks`) and `remote/info` (`GET /api/remote`).
//! The routes keep answering with the same bodies. The registry stays a poll: its consumers
//! come from a node process, and nothing says when they change.
//!
//! The folder watches kick them at each change of the folders (and every 30 s, their own safety
//! look); a check link or flag kicks the checks; a change of a pull request record kicks the
//! remote, which also reads `remote.json` at those moments.

use std::sync::Arc;

use argus_core::DocChange;
use argus_core::remote::{ModeSource, ci_roots, syncs};
use argus_core::{Coll, DocsEvent};
use argus_records::checks::{CheckRun, run_json};
use argus_records::replay_of;
use serde_json::{Map, Value, json};

use super::Records;
use crate::Services;
use crate::adapters::check_links::CheckLinks;
use crate::routes::known_keys_of;
use crate::services::side_feed::{Feed, put, put_all, start as start_feed};

const RELEASES_TASK: &str = "records-side-releases";
const CHECKS_TASK: &str = "records-side-checks";
const REMOTE_TASK: &str = "records-side-remote";
const REMOTE_ID: &str = "info";

/// The wake-ups of the three publishers.
#[derive(Default)]
pub(crate) struct RecordFeeds {
    pub(crate) releases: Arc<Feed>,
    pub(crate) checks: Arc<Feed>,
    pub(crate) remote: Arc<Feed>,
}

fn pending_prs(svc: &Services, keys: &[String]) -> usize {
    let boards = svc.boards();
    let waiting = |pr: &&Value| replay_of(pr).is_some_and(|r| r.is_pending());
    keys.iter()
        .filter_map(|k| boards.board(k))
        .map(|board| {
            let prs = board["prs"].as_object();
            prs.map_or(0, |m| m.values().filter(waiting).count())
        })
        .sum()
}

/// What `GET /api/remote` answers. Blocks on the disk.
pub(crate) fn remote_body(svc: &Services) -> Value {
    let keys: Vec<String> = known_keys_of(svc).into_iter().collect();
    let records = svc.records.as_ref();
    let counts = json!({
        "prs": pending_prs(svc, &keys),
        "releases": records.map_or(0, |r| r.releases.pending()),
        "packages": records.map_or(0, |r| r.registry.pending()),
        "checks": records.map_or(0, |r| r.checks.pending()),
    });
    let roots: Map<String, Value> = ci_roots(&svc.paths.coord_home)
        .into_iter()
        .map(|(key, dir)| (key, json!(dir)))
        .collect();
    let last: Map<String, Value> = syncs(&svc.paths.coord_home)
        .into_iter()
        .map(|(key, record)| (key, record.to_json()))
        .collect();
    let mode = svc.remote.mode().as_str();
    json!({ "mode": mode, "replay": counts, "ciRoots": roots, "syncs": last })
}

/// A run as the API shows it, with `run`: the `R-n` of the run engine that made it, or null. A
/// run the guard failed (it changed tracked files) is `failed` with the note in `guardNote`.
pub(crate) fn row_of(run: &CheckRun, links: &CheckLinks) -> Value {
    let mut row = run_json(run);
    row["run"] = json!(links.run_of(&run.project, &run.run_id));
    if let Some(note) = links.flag_of(&run.project, &run.run_id) {
        row["status"] = json!("failed");
        row["guardNote"] = json!(note);
    }
    row
}

fn publish_remote(svc: &Services) {
    put(svc, Coll::Remote, REMOTE_ID, remote_body(svc));
}

fn publish_releases(svc: &Services) {
    let Some(records) = &svc.records else {
        return;
    };
    let rows = records.releases.projects_json();
    let all: Vec<DocChange> = rows
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            Some(DocChange::set(
                Coll::Releases,
                row["project"].as_str()?,
                row.clone(),
            ))
        })
        .collect();
    put_all(svc, &[Coll::Releases], all);
}

fn publish_checks(svc: &Services) {
    let Some(records) = &svc.records else {
        return;
    };
    let links = CheckLinks::new(Arc::clone(&svc.db));
    let all: Vec<DocChange> = records
        .checks
        .runs()
        .iter()
        .map(|run| {
            let id = format!("{}:{}", run.project, run.id());
            DocChange::set(Coll::Checks, id, row_of(run, &links))
        })
        .collect();
    put_all(svc, &[Coll::Checks], all);
}

fn changes_prs(event: &DocsEvent) -> bool {
    event.changes.iter().any(|c| c.change.coll == Coll::Prs)
}

/// Kicks the remote feed when a pull request record changes.
fn follow_prs(svc: &Services, feed: &Arc<Feed>) {
    let feed = Arc::clone(feed);
    svc.keep(svc.bus.on_docs(move |event| {
        if changes_prs(event) {
            feed.kick();
        }
    }));
}

/// Starts the three publishers and what kicks them from the boards.
pub(crate) fn start(svc: &Arc<Services>, records: &Records) {
    let feeds = &records.feeds;
    follow_prs(svc, &feeds.remote);
    start_feed(svc, RELEASES_TASK, &feeds.releases, publish_releases);
    start_feed(svc, CHECKS_TASK, &feeds.checks, publish_checks);
    start_feed(svc, REMOTE_TASK, &feeds.remote, publish_remote);
}

pub(crate) fn stop(svc: &Services) {
    for name in [RELEASES_TASK, CHECKS_TASK, REMOTE_TASK] {
        svc.tasks.abort(name);
    }
}
