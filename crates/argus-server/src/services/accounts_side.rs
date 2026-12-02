//! The accounts view of the page as the doc `_portfolio/accountsStatus/status` (I-275): what
//! `GET /api/accounts` answers. It is kicked by the usage poll and the switch (they write the
//! `accounts` and `accountsState` docs), by every change of the settings and by a refusal.

use std::sync::Arc;

use argus_core::ids::PORTFOLIO;
use argus_core::{Coll, DocsEvent};
use serde_json::{Value, json};

use super::AccountsService;
use super::accounts_shown::shown_of;
use super::accounts_switch::app_version;
use super::side_feed::{Feed, put};
use crate::Services;

const ID: &str = "status";
/// The collections whose docs the view shows.
const READS: [Coll; 2] = [Coll::Accounts, Coll::AccountsState];

/// What `GET /api/accounts` answers. Blocks on the database and on the disk.
pub(crate) fn status_body(svc: &Services, accounts: &AccountsService) -> Value {
    let mut config = accounts.config().to_json();
    if let Some(object) = config.as_object_mut() {
        object.remove("accounts");
    }
    let shown = shown_of(svc, accounts);
    json!({
        "accounts": shown.accounts, "config": config, "appVersion": app_version(accounts),
        "next": shown.next, "run": shown.run,
    })
}

/// Writes the doc.
pub(crate) fn publish(svc: &Services) {
    if let Some(accounts) = &svc.accounts {
        put(svc, Coll::AccountsStatus, ID, status_body(svc, accounts));
    }
}

fn reads_accounts(event: &DocsEvent) -> bool {
    event.scope == PORTFOLIO && event.changes.iter().any(|c| READS.contains(&c.change.coll))
}

/// Kicks `feed` when an accounts doc changes.
pub(crate) fn follow(svc: &Services, feed: &Arc<Feed>) {
    let feed = Arc::clone(feed);
    svc.keep(svc.bus.on_docs(move |event| {
        if reads_accounts(event) {
            feed.kick();
        }
    }));
}
