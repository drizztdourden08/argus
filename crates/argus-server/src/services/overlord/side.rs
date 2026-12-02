//! The hosted Overlord's side channels as docs of `_portfolio/overlord` (I-275): `status` (what
//! `GET /api/overlord/status` answers), `queue` (`GET /api/overlord/queue`) and `approvals`
//! (`GET /api/overlord/approvals`). The routes keep answering with the same bodies.
//!
//! The status is kicked by the session state, by the child's lines and by the changes of the mode,
//! the key, the settings and the rules. The queue and the approvals are kicked by the approval gate,
//! by the messages held for the child and by the docs they read (wakes, stalls, notices).

use std::sync::Arc;

use argus_core::ids::PORTFOLIO;
use argus_core::{Coll, DocsEvent};
use argus_overlord::rules::next_rule;
use argus_overlord::session::activity::activity;
use serde_json::{Value, json};

use super::config::{is_live, is_shadow};
use super::{keeper, rules};
use crate::Services;
use crate::adapters::overlord::queue;
use crate::services::side_feed::{Feed, put, start as start_feed};

const TASK: &str = "overlord-side";
const STATUS_ID: &str = "status";
const QUEUE_ID: &str = "queue";
const APPROVALS_ID: &str = "approvals";
/// How many approvals the list holds, newest first.
const APPROVALS_LIST: usize = 50;
/// The collections whose docs the queue reads.
const QUEUE_COLLS: [Coll; 3] = [Coll::Wakes, Coll::Stalls, Coll::Entries];

fn mode(svc: &Services) -> &'static str {
    if svc.shadow || (!is_live(svc) && is_shadow(svc)) {
        "shadow"
    } else if is_live(svc) {
        "live"
    } else {
        "off"
    }
}

/// The next rule's time, period and title; all null with none or when the store fails.
fn next_rule_fields(svc: &Services) -> (Value, Value, Value) {
    let all = rules::list(svc).unwrap_or_default();
    match next_rule(&all) {
        Some(rule) => (
            json!(rule.next_run_at),
            json!(rule.every_min),
            json!(rule.title),
        ),
        None => (Value::Null, Value::Null, Value::Null),
    }
}

/// What `GET /api/overlord/status` answers. Blocks on the database.
pub(crate) fn status_body(svc: &Services) -> Value {
    let (rule_at, rule_every, rule_title) = next_rule_fields(svc);
    let state = svc.overlord.state();
    let tool = svc.overlord.link().is_some_and(|l| l.tool_in_flight());
    json!({
        "mode": mode(svc),
        "status": state.status,
        "activity": activity(state.status, tool),
        "pid": state.pid,
        "startedAt": state.started_at,
        "sessionId": state.session_id,
        "problem": keeper::problem(svc),
        "nextRuleAt": rule_at,
        "nextRuleEveryMin": rule_every,
        "nextRuleTitle": rule_title,
    })
}

/// What `GET /api/overlord/approvals` answers.
pub(crate) fn approvals_body(svc: &Services) -> Value {
    json!({ "approvals": svc.overlord_approvals.recent(APPROVALS_LIST) })
}

fn publish_status(svc: &Services) {
    put(svc, Coll::Overlord, STATUS_ID, status_body(svc));
}

fn publish_queue(svc: &Services) {
    put(svc, Coll::Overlord, QUEUE_ID, queue::body(svc));
    put(svc, Coll::Overlord, APPROVALS_ID, approvals_body(svc));
}

/// Kicks the queue feed at every change of the approval gate.
fn follow_gate(svc: &Arc<Services>) {
    let mut changes = svc.overlord_approvals.changes();
    let feed = Arc::clone(&svc.overlord.queue);
    svc.tasks.keep(
        TASK,
        tokio::spawn(async move {
            while changes.changed().await.is_ok() {
                feed.kick();
            }
        }),
    );
}

fn reads_queue(event: &DocsEvent, board: &str) -> bool {
    let scope = event.scope == board || event.scope == PORTFOLIO;
    scope
        && event
            .changes
            .iter()
            .any(|c| QUEUE_COLLS.contains(&c.change.coll))
}

/// Kicks the queue feed when a doc the queue reads changes.
fn follow_docs(svc: &Services) {
    let (board, feed): (String, Arc<Feed>) = (svc.overlord(), Arc::clone(&svc.overlord.queue));
    svc.keep(svc.bus.on_docs(move |event| {
        if reads_queue(event, &board) {
            feed.kick();
        }
    }));
}

/// Starts the two publishers and what kicks them.
pub(crate) fn start(svc: &Arc<Services>) {
    follow_gate(svc);
    follow_docs(svc);
    start_feed(svc, TASK, &svc.overlord.status, publish_status);
    start_feed(svc, TASK, &svc.overlord.queue, publish_queue);
}

pub(crate) fn stop(svc: &Services) {
    svc.tasks.abort(TASK);
}
