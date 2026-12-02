//! The side channels of the page as documents (I-275). A producer that knows when a value may have
//! changed calls [`Feed::kick`]; a task waits for a short quiet, then recomputes the value and
//! writes it to `_portfolio` through the hash gate, so an unchanged value never reaches the
//! stream. Every feed is kicked once at start, so its docs exist before the first change.

use std::sync::Arc;
use std::time::Duration;

use argus_core::ids::PORTFOLIO;
use argus_core::{Coll, DocChange};
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::Services;

/// How long a burst of kicks settles before the value is read again.
const QUIET: Duration = Duration::from_millis(250);

/// The wake-up of one publisher: cheap to kick from any thread. A kick that arrives while the
/// publisher works makes it run once more.
#[derive(Default)]
pub(crate) struct Feed {
    kicked: Notify,
}

impl Feed {
    /// Asks the publisher to read its value again.
    pub(crate) fn kick(&self) {
        self.kicked.notify_one();
    }
}

/// Writes one doc of `coll` in `_portfolio`; the store skips it when the value is the same.
pub(crate) fn put(svc: &Services, coll: Coll, id: &str, body: Value) {
    let change = DocChange::set(coll, id.to_owned(), body);
    if let Err(e) = svc.db.docs().apply(PORTFOLIO, &[change]) {
        let detail = json!({ "coll": coll.as_str(), "id": id, "error": e.to_string() });
        svc.log.warn("side doc not written", detail);
    }
}

/// Sets every doc in `all` and deletes the rows of `colls` that `all` no longer has, in one
/// write of `_portfolio`; the store skips what did not change.
pub(crate) fn put_all(svc: &Services, colls: &[Coll], all: Vec<DocChange>) {
    if let Err(e) = svc.db.docs().replace(PORTFOLIO, colls, all) {
        let names: Vec<&str> = colls.iter().map(|c| c.as_str()).collect();
        let detail = json!({ "colls": names, "error": e.to_string() });
        svc.log.warn("side docs not written", detail);
    }
}

/// Starts the publisher `name`: after each kick, and once now, it runs `publish` on a blocking
/// thread. `Tasks::abort(name)` ends it at stop.
pub(crate) fn start(
    svc: &Arc<Services>,
    name: &'static str,
    feed: &Arc<Feed>,
    publish: fn(&Services),
) {
    let (owned, waiting) = (Arc::clone(svc), Arc::clone(feed));
    let task = tokio::spawn(async move {
        loop {
            waiting.kicked.notified().await;
            tokio::time::sleep(QUIET).await;
            let work = Arc::clone(&owned);
            let _ = tokio::task::spawn_blocking(move || publish(&work)).await;
        }
    });
    svc.tasks.keep(name, task);
    feed.kick();
}
