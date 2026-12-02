//! The part of a project board these services look at: its agents and its threads.

use crate::old::OldAgents;
use crate::record::{Record, id_of, is_set, text};
use argus_core::lead::LEAD_ROLE;
use serde_json::{Map, Value};

/// A board as the services see it, both collections in file order.
#[derive(Debug, Clone, Default)]
pub struct Board {
    /// The `agents` collection.
    pub agents: Vec<Record>,
    /// The `threads` collection.
    pub threads: Vec<Record>,
    /// The `items` collection; only a write fills it, a snapshot leaves it empty.
    pub items: Vec<Record>,
    /// The agents a view left out of `agents`: they ended long ago and a pass reads them only by
    /// field. Empty for a board read whole.
    pub old: OldAgents,
}

/// Whether a thread has ended.
#[must_use]
pub fn thread_ended(thread: &Record) -> bool {
    matches!(text(thread, "status"), Some("done" | "archived"))
}

impl Board {
    /// The thread with this id.
    #[must_use]
    pub fn thread(&self, id: &str) -> Option<&Record> {
        self.threads.iter().find(|t| id_of(t) == id)
    }

    /// The agent with this id, for writing.
    pub fn agent_mut(&mut self, id: &str) -> Option<&mut Record> {
        self.agents.iter_mut().find(|a| id_of(a) == id)
    }

    /// The agent with this id, for writing; an old one is copied whole into `agents` first.
    pub fn agent_mut_or_old(&mut self, id: &str) -> Option<&mut Record> {
        if self.agents.iter().all(|a| id_of(a) != id) {
            let whole = self.old.take_whole(id)?;
            self.agents.push(whole);
        }
        self.agent_mut(id)
    }

    /// Whether the board has any agent, in `agents` or among the old ones.
    #[must_use]
    pub fn has_agents(&self) -> bool {
        !self.agents.is_empty() || !self.old.is_empty()
    }

    /// The item with this id, for writing.
    pub fn item_mut(&mut self, id: &str) -> Option<&mut Record> {
        self.items.iter_mut().find(|i| id_of(i) == id)
    }

    /// The first lead thread that has not ended.
    #[must_use]
    pub fn lead(&self) -> Option<String> {
        self.threads
            .iter()
            .find(|t| text(t, "role") == Some(LEAD_ROLE) && !thread_ended(t))
            .map(|t| id_of(t).to_owned())
    }

    /// The thread to tell about an agent: its own while it lives, else the lead.
    #[must_use]
    pub fn wake_target(&self, agent: &Record) -> Option<String> {
        let own = text(agent, "thread").and_then(|id| self.thread(id));
        match own {
            Some(t) if !thread_ended(t) && !is_set(t, "placeholder") => Some(id_of(t).to_owned()),
            _ => self.lead(),
        }
    }
}

/// The documents of the collection `name` of a board file, in file order.
#[must_use]
pub fn records(root: &Value, name: &str) -> Vec<Record> {
    let docs = root.get(name).and_then(Value::as_object);
    docs.map(|m| m.values().filter_map(|v| v.as_object().cloned()).collect())
        .unwrap_or_default()
}

/// Sets these documents, by their id, in the collection `name` of a board file.
pub fn put_back(root: &mut Value, name: &str, docs: &[Record]) {
    let Some(map) = root.as_object_mut() else {
        return;
    };
    let entry = map
        .entry(name.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(target) = entry.as_object_mut() else {
        return;
    };
    for doc in docs {
        target.insert(id_of(doc).to_owned(), Value::Object(doc.clone()));
    }
}
