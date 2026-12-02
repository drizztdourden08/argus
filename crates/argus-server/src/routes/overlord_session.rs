//! The hosted Overlord's session, for the owner's page only:
//! `GET /api/overlord/status` is `{mode, status, activity, pid, startedAt, sessionId}` (`activity` is
//! `off`, `idle`, `thinking` or `working`) with `nextRuleAt`, `nextRuleEveryMin` and `nextRuleTitle`
//! (the enabled rule due first, all null with none or when the rules cannot be read) and `problem`
//! (null while a child runs, else one plain sentence of why not, such as "no API key is saved" or
//! the last start fault with "retrying in N s"; a missing mode is `live`) and
//! `POST /api/overlord/control` with `{action: start|stop|restart}` answers the same shape.

use argus_core::{ApiError, ErrorCode};

use super::overlord::web_only;
use crate::reply::json_reply;
use crate::router::Reply;
use crate::services::overlord::control;
use crate::services::overlord::side::status_body;
use crate::{Ctx, RouteOpts, Router};

const SMALL: usize = 8 * 1024;

async fn show(ctx: Ctx) -> Reply {
    web_only(&ctx, false)?;
    Ok(json_reply(200, &status_body(&ctx.svc)))
}

fn refusal(fault: control::Refused) -> ApiError {
    ApiError::new(ErrorCode::Conflict, fault.sentence())
}

async fn act(ctx: Ctx) -> Reply {
    web_only(&ctx, true)?;
    let body = ctx.json().await?;
    let done = match body["action"].as_str() {
        Some("start") => control::start(&ctx.svc).await,
        Some("stop") => control::stop(&ctx.svc).await,
        Some("restart") => control::restart(&ctx.svc).await,
        _ => {
            return Err(ApiError::bad_request(
                "action must be start, stop or restart",
            ));
        }
    };
    done.map_err(refusal)?;
    Ok(json_reply(200, &status_body(&ctx.svc)))
}

/// Registers the session routes.
pub fn register(r: &mut Router) {
    let small = RouteOpts {
        max_bytes: SMALL,
        ..RouteOpts::default()
    };
    r.get("/api/overlord/status", show);
    r.add("POST", "/api/overlord/control", small, act);
}
