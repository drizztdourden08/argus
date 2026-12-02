//! What the local remote shows the pages (docs/local-remote.md, the API section):
//!
//! - `GET /api/remote` is `{mode, replay: {prs, releases, packages, checks}, ciRoots, syncs}`: the
//!   switch, the counts of records that wait for the owner's go (`replay.state` is `pending`), the
//!   integration checkouts of `coord remote ci-root` (project key to folder) and the last full
//!   remote sync of each project (`coord remote synced`; project key to `{at, by, note}`)
//! - `GET /api/releases` is `{projects: [{project, channels}]}` and `GET /api/p/<key>/releases`
//!   is `{channels}`: versions per channel, newest first, with the files and the version
//!   `latest.yml` points at
//! - `GET /api/p/<key>/checks?commit=&pr=&run=` is `{runs}` newest first, with ids `C-n`, and
//!   `GET /api/p/<key>/checks/<C-n>/log?step=<i>` is the log text of a step; each run has `run`,
//!   the `R-n` of the run engine that made it (`POST /api/p/<key>/checks`), or null; a run that
//!   changed tracked files is `failed` with `guardNote`
//! - `GET /api/registry` is `{builds, consumers, scopeRedirected, consumersNote}`: the local
//!   package builds and the checkouts that use them

use std::sync::Arc;

use argus_core::ApiError;
use axum::http::header;
use serde_json::{Value, json};

use super::blocking::blocking;
use super::params::{key, records};
use crate::adapters::check_links::CheckLinks;
use crate::reply::{bytes_reply, json_reply};
use crate::router::Reply;
use crate::services::records::side::{remote_body, row_of};
use crate::{Ctx, Router};

/// The most of a log sent: the end of it when it is longer.
const LOG_MAX: u64 = 4 * 1024 * 1024;

async fn remote(ctx: Ctx) -> Reply {
    let svc = Arc::clone(&ctx.svc);
    let body = blocking(move || remote_body(&svc)).await?;
    Ok(json_reply(200, &body))
}

async fn releases(ctx: Ctx) -> Reply {
    let records = records(&ctx)?;
    let projects = blocking(move || records.releases.projects_json()).await?;
    Ok(json_reply(200, &json!({ "projects": projects })))
}

async fn project_releases(ctx: Ctx) -> Reply {
    let (records, key) = (records(&ctx)?, key(&ctx)?);
    let channels = blocking(move || records.releases.channels_json(&key)).await?;
    Ok(json_reply(200, &json!({ "channels": channels })))
}

async fn checks(ctx: Ctx) -> Reply {
    let (records, key) = (records(&ctx)?, key(&ctx)?);
    let (commit, pr) = (
        ctx.query("commit").map(str::to_owned),
        ctx.query("pr").map(str::to_owned),
    );
    let (links, run) = (
        CheckLinks::new(Arc::clone(&ctx.svc.db)),
        ctx.query("run").map(str::to_owned),
    );
    let rows = blocking(move || {
        let runs = records
            .checks
            .of_project(&key, commit.as_deref(), pr.as_deref());
        runs.iter()
            .map(|r| row_of(r, &links))
            .filter(|row| run.as_deref().is_none_or(|rid| row["run"] == rid))
            .collect::<Vec<Value>>()
    })
    .await?;
    Ok(json_reply(200, &json!({ "runs": rows })))
}

fn tail(path: &std::path::Path) -> Option<(Vec<u8>, bool)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let cut = len > LOG_MAX;
    file.seek(SeekFrom::Start(len.saturating_sub(LOG_MAX)))
        .ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some((bytes, cut))
}

async fn check_log(ctx: Ctx) -> Reply {
    let (records, key) = (records(&ctx)?, key(&ctx)?);
    let id = ctx.param("id").to_owned();
    let step: usize = ctx
        .query("step")
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| ApiError::bad_request("step must be the number of a step"))?;
    let found = blocking(move || {
        let run = records.checks.find(&key, &id)?;
        tail(&records.checks.step_log(&run, step)?)
    })
    .await?;
    let (bytes, cut) = found.ok_or_else(|| ApiError::not_found("no such log"))?;
    let len = bytes.len().to_string();
    let mut headers = vec![
        (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
        (header::CONTENT_LENGTH, len.as_str()),
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    if cut {
        headers.push((header::HeaderName::from_static("x-log-truncated"), "start"));
    }
    Ok(bytes_reply(200, bytes, &headers))
}

async fn registry(ctx: Ctx) -> Reply {
    let records = records(&ctx)?;
    let reader = Arc::clone(&records);
    let builds = blocking(move || reader.registry.builds()).await?;
    let consumers = records.consumers.get().await;
    let redirected = !consumers.list.is_empty();
    Ok(json_reply(
        200,
        &json!({
            "builds": builds, "consumers": consumers.list,
            "scopeRedirected": redirected, "consumersNote": consumers.note,
        }),
    ))
}

/// Registers the routes of the local remote.
pub fn register(r: &mut Router) {
    r.get("/api/remote", remote);
    r.get("/api/releases", releases);
    r.get("/api/p/:key/releases", project_releases);
    r.get("/api/p/:key/checks", checks);
    r.get("/api/p/:key/checks/:id/log", check_log);
    r.get("/api/registry", registry);
}
