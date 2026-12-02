//! The agents that ended a while ago, held apart from the parsed board. A board holds thousands of
//! ended agent records and almost nobody reads them; parsed they are most of its memory. The
//! archive keeps each one as two compact texts: the slim record the readers use (the fields of
//! [`ENDED_KEYS`] plus a few more) and the whole record, so an export can still build the exact
//! doc. It also keeps, for each item, the latest stamp of any archived agent that works on it,
//! and a typed [`Brief`] of each agent, so a reader that filters the archive parses only the
//! records that pass.

mod brief;
mod split;

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::Board;
use crate::json::map_mut;

pub use brief::Brief;
pub use split::{GRACE_MS, split};

/// One record of an `agents` collection.
pub type Record = Map<String, Value>;

/// The fields the reconcile pass and the evidence read from an ended record that is too old to
/// reopen: its ids and transcript (the claimed ids, the duplicate groups, the session folders),
/// the flags that rank it as the keeper of a duplicate group, and the fields a keeper takes over.
pub const ENDED_KEYS: [&str; 23] = [
    "id",
    "status",
    "thread",
    "transcriptFile",
    "claudeId",
    "hookId",
    "source",
    "leadBound",
    "archivedAt",
    "deletedAt",
    "finishedAt",
    "duplicateOf",
    "lost",
    "modelUsed",
    "name",
    "task",
    "model",
    "modelWhy",
    "kind",
    "item",
    "branch",
    "worktree",
    "checkinMin",
];

/// What the archive keeps in its slim record besides [`ENDED_KEYS`]: the worktree facts read the
/// linked items, the watcher reads when a record was last touched.
const EXTRA_KEYS: [&str; 2] = ["items", "updatedAt"];

struct Entry {
    brief: Brief,
    slim: Box<str>,
    raw: Box<str>,
}

/// The ended agents of one board that left its parsed copy.
#[derive(Default)]
pub struct AgentArchive {
    entries: Vec<Entry>,
    index: HashMap<Box<str>, usize>,
    last_by_item: HashMap<Box<str>, i64>,
}

impl std::fmt::Debug for AgentArchive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AgentArchive({} agents)", self.entries.len())
    }
}

/// The keys a slim record keeps.
fn slim_keys() -> impl Iterator<Item = &'static str> {
    ENDED_KEYS.into_iter().chain(EXTRA_KEYS)
}

impl AgentArchive {
    fn from_parts(entries: Vec<Entry>, last_by_item: HashMap<Box<str>, i64>) -> Self {
        let index = entries
            .iter()
            .enumerate()
            .map(|(at, e)| (Box::from(e.brief.id()), at))
            .collect();
        AgentArchive {
            entries,
            index,
            last_by_item,
        }
    }

    /// How many agents the archive holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the archive holds no agent.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether an agent id is archived.
    #[must_use]
    pub fn contains(&self, id: &str) -> bool {
        self.index.contains_key(id)
    }

    /// The archived agents as slim records with their ids, in the order the board held them.
    pub fn slim(&self) -> impl Iterator<Item = (&str, Record)> {
        self.entries.iter().filter_map(|e| {
            let record = serde_json::from_str::<Record>(&e.slim).ok()?;
            Some((e.brief.id(), record))
        })
    }

    /// The filter fields of every archived agent, in the order the board held them. Nothing is
    /// parsed.
    pub fn briefs(&self) -> impl Iterator<Item = &Brief> {
        self.entries.iter().map(|e| &e.brief)
    }

    /// One archived agent as a slim record.
    #[must_use]
    pub fn slim_of(&self, id: &str) -> Option<Record> {
        let entry = self.entries.get(*self.index.get(id)?)?;
        serde_json::from_str(&entry.slim).ok()
    }

    /// One archived agent, whole.
    #[must_use]
    pub fn whole(&self, id: &str) -> Option<Record> {
        let entry = self.entries.get(*self.index.get(id)?)?;
        serde_json::from_str(&entry.raw).ok()
    }

    /// The latest stamp (epoch ms) of an archived agent that works on the item; 0 when none does.
    #[must_use]
    pub fn last_for_item(&self, item: &str) -> i64 {
        self.last_by_item.get(item).copied().unwrap_or(0)
    }

    /// Puts every archived agent back into the `agents` section of a board, whole, so the board
    /// is the one before the split.
    pub fn restore_into(&self, board: &mut Board) {
        let agents = map_mut(board, "agents");
        for entry in &self.entries {
            if let Ok(record) = serde_json::from_str::<Value>(&entry.raw) {
                agents.insert(entry.brief.id().to_owned(), record);
            }
        }
    }
}
