//! `POST /api/coord/run`: runs one `coord` call inside the server for `argus coord`, which sends
//! a [`ServedRequest`] and prints the [`ServedReply`]. Past the security gate (loopback, Host,
//! Content-Type, the bearer) the route refuses a browser (any Origin or Sec-Fetch-Site), another
//! version, another home and a call the CLI keeps; every refusal runs nothing, so the client
//! runs the verb on the files. At most [`SLOTS`] calls run at once, each on a blocking thread.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use argus_coord::cli::is_served;
use argus_coord::client::served_protocol::{
    CRATE_VERSION, PATH, PROTOCOL, ServedReply, ServedRequest, VERSION_HEADER,
};
use argus_coord::{Env, Invocation};
use argus_core::counters::{self, Counter};
use argus_core::{ApiError, ErrorCode};
use serde_json::to_value;
use tokio::sync::Semaphore;

use super::blocking::blocking;
use crate::reply::json_reply;
use crate::router::Reply;
use crate::{Ctx, RouteOpts, Router, Services};

/// How many calls run at once.
const SLOTS: usize = 16;

/// The largest request: a hook payload rides in it.
const MAX_BYTES: usize = 16 * 1024 * 1024;

/// How long a call waits for a slot before the client runs it on the files.
const SLOT_WAIT: Duration = Duration::from_secs(2);

/// How long a stop waits for the running calls to finish.
const DRAIN_WAIT: Duration = Duration::from_secs(10);

static RUNNING: Semaphore = Semaphore::const_new(SLOTS);

fn refused(code: ErrorCode, why: &str) -> ApiError {
    ApiError::new(code, why)
}

/// A browser page never runs a `coord` call: no Origin and no Sec-Fetch-Site at all.
fn no_page(ctx: &Ctx) -> Result<(), ApiError> {
    let marked = ctx.headers.contains_key("origin") || ctx.headers.contains_key("sec-fetch-site");
    if marked {
        return Err(refused(
            ErrorCode::Forbidden,
            "coord run is for the CLI only",
        ));
    }
    Ok(())
}

fn same_version(ctx: &Ctx) -> Result<(), ApiError> {
    match ctx.header(VERSION_HEADER) {
        Some(v) if v == CRATE_VERSION => Ok(()),
        _ => Err(refused(ErrorCode::Conflict, "another version of coord")),
    }
}

/// Whether two folders are the same one, by their canonical paths.
fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

fn admitted(svc: &Services, req: &ServedRequest) -> Result<(), ApiError> {
    if req.v != PROTOCOL {
        return Err(refused(ErrorCode::Conflict, "another protocol of coord"));
    }
    if !is_served(&req.argv) {
        return Err(refused(ErrorCode::Conflict, "this verb runs on the files"));
    }
    if !same_dir(Path::new(&req.home), &svc.paths.coord_home) {
        return Err(refused(ErrorCode::Conflict, "another coord home"));
    }
    if !svc.board_writes {
        return Err(ApiError::unavailable("the server is in shadow mode"));
    }
    if !svc.coord_ready.load(Ordering::SeqCst) {
        return Err(ApiError::unavailable("the board is recovering"));
    }
    Ok(())
}

/// Runs the call with captured streams: its reply, and the time it took.
fn execute(req: &ServedRequest) -> ServedReply {
    let pairs: Vec<(&str, &str)> = req
        .env
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let argv: Vec<&str> = req.argv.iter().map(String::as_str).collect();
    let cwd = Path::new(&req.cwd).to_path_buf();
    let (mut inv, out, err) = Invocation::captured(&argv, Env::of(&pairs), cwd, &req.stdin);
    let started = Instant::now();
    let code = argus_coord::run(&mut inv);
    let micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    counters::bump(Counter::CoordServed);
    counters::add(Counter::CoordServedMicros, micros);
    ServedReply {
        code,
        stdout: out.text(),
        stderr: err.text(),
    }
}

async fn run(ctx: Ctx) -> Reply {
    no_page(&ctx)?;
    same_version(&ctx)?;
    let body = ctx.json().await?;
    let req: ServedRequest = serde_json::from_value(body)
        .map_err(|e| ApiError::bad_request(format!("invalid body: {e}")))?;
    admitted(&ctx.svc, &req)?;
    let slot = tokio::time::timeout(SLOT_WAIT, RUNNING.acquire())
        .await
        .map_err(|_| ApiError::unavailable("every slot of coord run is busy"))?;
    let _slot = slot.map_err(|_| ApiError::internal())?;
    let reply = blocking(move || execute(&req)).await?;
    let value = to_value(&reply).map_err(|_| ApiError::internal())?;
    Ok(json_reply(200, &value))
}

/// Before the truth stops: refuses new calls, then waits (bounded) for the running ones to end.
pub(crate) async fn quiesce(svc: &Services) {
    svc.coord_ready.store(false, Ordering::SeqCst);
    let all = u32::try_from(SLOTS).unwrap_or(u32::MAX);
    let _drained = tokio::time::timeout(DRAIN_WAIT, RUNNING.acquire_many(all)).await;
}

/// Registers the coord route.
pub fn register(r: &mut Router) {
    let opts = RouteOpts {
        max_bytes: MAX_BYTES,
        ..RouteOpts::default()
    };
    r.add("POST", PATH, opts, run);
}
