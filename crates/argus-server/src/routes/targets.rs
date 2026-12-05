//! The cargo `target` folders of the known projects and worktrees:
//!
//! - `GET /api/targets` is `{targets, lastPrune, shadow}`: one row per target folder with its path, size, last
//!   change and what the next prune would do (`busy`, `removeWhole`, `trimIncremental`, `keep`), and the last prune
//!   of this run (`null` before one)
//! - `POST /api/targets/prune` prunes now and answers `{at, done, freedBytes, failed}`. 403 `read_only` in shadow
//!   mode, 409 `conflict` while the worktrees were not scanned yet

use std::sync::Arc;

use serde_json::json;

use super::blocking::blocking;
use crate::reply::json_reply;
use crate::router::Reply;
use crate::services::targets;
use crate::{Ctx, RouteOpts, Router};

const SMALL: usize = 1024;

async fn show(ctx: Ctx) -> Reply {
    let svc = Arc::clone(&ctx.svc);
    let rows = blocking(move || targets::report(&svc)).await??;
    let last = ctx.svc.targets.as_ref().and_then(|t| t.last_prune());
    let body = json!({
        "targets": rows,
        "lastPrune": last,
        "shadow": ctx.svc.shadow,
    });
    Ok(json_reply(200, &body))
}

async fn prune(ctx: Ctx) -> Reply {
    let svc = Arc::clone(&ctx.svc);
    let outcome = blocking(move || targets::prune(&svc, true)).await??;
    Ok(json_reply(200, &json!(outcome)))
}

/// Registers the cargo target routes.
pub fn register(r: &mut Router) {
    let small = RouteOpts {
        max_bytes: SMALL,
        ..RouteOpts::default()
    };
    r.get("/api/targets", show);
    r.add("POST", "/api/targets/prune", small, prune);
}
