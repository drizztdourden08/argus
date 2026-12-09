//! Whether a thread's board page is already open: the server lists the open boards at
//! `GET /api/presence`. A server that is down or slow means "not known".

use std::time::Duration;

use serde_json::Value;

use super::ctx::Hook;
use crate::client::dashboard_client;

/// The longest a session start waits for the presence list.
const PRESENCE_TIMEOUT: Duration = Duration::from_millis(1000);

/// Whether the rows of `{"open": rows}` hold a board of `thread` in `project`.
fn holds(body: &Value, project: &str, thread: &str) -> bool {
    body["open"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|row| row["project"] == project && row["thread"] == thread)
    })
}

/// Whether the board of `thread` in `project` is open in a browser tab right now.
pub fn board_open(hook: &Hook<'_>, project: &str, thread: &str) -> bool {
    let Ok(client) = dashboard_client(hook.env, &hook.paths, false) else {
        return false;
    };
    client
        .request_within(PRESENCE_TIMEOUT, "GET", "/api/presence", None)
        .is_ok_and(|body| holds(&body, project, thread))
}
