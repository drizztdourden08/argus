//! The `agents` docs of the doc store, where the watcher keeps the `live` field of a record,
//! and the wake engine as the sub-agent services take it.

use std::sync::Arc;

use argus_agents::record::Record;
use argus_agents::{AgentsError, LiveDocs, WakeEvent, WakeSink};
use argus_core::{Coll, DocChange};
use argus_store::Db;
use argus_sync::OverlaySignal;
use serde_json::Value;

use crate::services::{WakeHook, WakeRequest};

/// The agents docs of a database.
pub struct AgentDocs {
    db: Arc<Db>,
    signal: Option<OverlaySignal>,
}

impl AgentDocs {
    /// The docs of a database.
    #[must_use]
    pub fn new(db: Arc<Db>) -> Self {
        AgentDocs { db, signal: None }
    }

    /// Tells the sync service whenever a live field was stored, so its next export builds the
    /// agents docs again.
    #[must_use]
    pub fn signalling(mut self, signal: OverlaySignal) -> Self {
        self.signal = Some(signal);
        self
    }
}

impl LiveDocs for AgentDocs {
    fn get(&self, key: &str, id: &str) -> Option<Record> {
        let row = self.db.docs().get(key, Coll::Agents, id).ok()??;
        row.data.as_object().cloned()
    }

    fn set(&self, key: &str, id: &str, data: Record) -> Result<(), AgentsError> {
        let change = DocChange::set(Coll::Agents, id, Value::Object(data));
        let done = self
            .db
            .docs()
            .apply(key, &[change])
            .map(|_| ())
            .map_err(|e| AgentsError::Docs(format!("{key}/{id}"), e.to_string()));
        if let Some(signal) = self.signal.as_ref().filter(|_| done.is_ok()) {
            signal.changed();
        }
        done
    }
}

/// The wake service for the reaper and the reconciler.
pub struct AgentWakes {
    hook: WakeHook,
}

impl AgentWakes {
    /// Wakes through `hook`.
    #[must_use]
    pub fn new(hook: WakeHook) -> Self {
        AgentWakes { hook }
    }
}

impl WakeSink for AgentWakes {
    fn submit(&self, events: &[WakeEvent]) -> Result<(), AgentsError> {
        let wakes: Vec<WakeRequest> = events
            .iter()
            .map(|e| WakeRequest::about(&e.scope, &e.thread, &e.reason, &e.subject, &e.text))
            .collect();
        self.hook.submit(&wakes).map_err(AgentsError::Wake)
    }
}
