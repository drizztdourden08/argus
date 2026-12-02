//! A board document is a JSON object with fields the crate does not own, so records stay JSON
//! objects. These are the accessors, the edit lists and the stamp every service uses.

use crate::iso::{format_iso, parse_iso};
use serde_json::{Map, Value};

/// One document of the `agents` collection (or a thread), as the board file keeps it.
pub type Record = Map<String, Value>;

/// The statuses that count as running.
pub const LIVE_STATUSES: [&str; 3] = ["working", "waiting", "stop-requested"];

/// The text of a string field.
#[must_use]
pub fn text<'a>(record: &'a Record, key: &str) -> Option<&'a str> {
    record.get(key)?.as_str()
}

/// The text of a string field that is not empty.
#[must_use]
pub fn filled<'a>(record: &'a Record, key: &str) -> Option<&'a str> {
    text(record, key).filter(|s| !s.is_empty())
}

/// Whether a value is truthy the way the Node code reads it.
#[must_use]
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// Whether a field is present and truthy.
#[must_use]
pub fn is_set(record: &Record, key: &str) -> bool {
    record.get(key).is_some_and(truthy)
}

/// The moment a timestamp field holds, in epoch milliseconds.
#[must_use]
pub fn ms_of(record: &Record, key: &str) -> Option<i64> {
    text(record, key).and_then(parse_iso)
}

/// The id of a document, empty when it has none.
#[must_use]
pub fn id_of(record: &Record) -> &str {
    text(record, "id").unwrap_or("")
}

/// The id Claude gave the sub-agent: `claudeId`, else its older name `hookId`.
#[must_use]
pub fn claude_id_of(record: &Record) -> Option<String> {
    filled(record, "claudeId")
        .or_else(|| filled(record, "hookId"))
        .map(str::to_owned)
}

/// What a filter reads of an agent: a whole or slim record, or the [`Brief`] of an archived one.
/// A brief answers only the fields it keeps, every one a filter of the store reads.
pub trait Fields {
    /// The text of a string field.
    fn text(&self, key: &str) -> Option<&str>;
    /// Whether a field is present and truthy.
    fn flag(&self, key: &str) -> bool;
}

impl Fields for Record {
    fn text(&self, key: &str) -> Option<&str> {
        text(self, key)
    }

    fn flag(&self, key: &str) -> bool {
        is_set(self, key)
    }
}

impl Fields for Brief {
    fn text(&self, key: &str) -> Option<&str> {
        Brief::text(self, key)
    }

    fn flag(&self, key: &str) -> bool {
        self.is_set(key)
    }
}

/// The text of a string field that is not empty, of any [`Fields`].
#[must_use]
pub fn filled_of<'a>(agent: &'a dyn Fields, key: &str) -> Option<&'a str> {
    agent.text(key).filter(|s| !s.is_empty())
}

/// [`claude_id_of`] for any [`Fields`].
#[must_use]
pub fn claude_id_in(agent: &dyn Fields) -> Option<&str> {
    filled_of(agent, "claudeId").or_else(|| filled_of(agent, "hookId"))
}

/// Whether the status is a live one, whatever else the record says.
#[must_use]
pub fn has_live_status(record: &dyn Fields) -> bool {
    record
        .text("status")
        .is_some_and(|s| LIVE_STATUSES.contains(&s))
}

/// Whether a reconcile pass at `at` needs the whole record: it runs, or it was closed `done` or
/// `stopped` within `reopen_ms`, so the pass may reopen it. Any other record is only read for
/// the fields of [`ENDED_KEYS`].
#[must_use]
pub fn needs_whole(record: &dyn Fields, at: i64, reopen_ms: i64) -> bool {
    let closed = matches!(record.text("status"), Some("done" | "stopped"));
    let finished = record.text("finishedAt").and_then(parse_iso).unwrap_or(0);
    has_live_status(record) || (closed && at - finished <= reopen_ms)
}

pub use argus_board::agent_archive::{Brief, ENDED_KEYS};

/// The record cut down to [`ENDED_KEYS`].
#[must_use]
pub fn slim(record: &Record) -> Record {
    ENDED_KEYS
        .iter()
        .filter_map(|key| record.get(*key).map(|v| ((*key).to_owned(), v.clone())))
        .collect()
}

/// Whether the agent counts as running: a live status that is not archived or deleted.
#[must_use]
pub fn is_live(record: &dyn Fields) -> bool {
    has_live_status(record) && !record.flag("archivedAt") && !record.flag("deletedAt")
}

/// Records one change the way the board does: the revision, who and when.
pub fn stamp(record: &mut Record, actor: &str, now_ms: i64) {
    let rev = record.get("rev").and_then(Value::as_i64).unwrap_or(0) + 1;
    record.insert("updatedAt".into(), Value::String(format_iso(now_ms)));
    record.insert("updatedBy".into(), Value::String(actor.into()));
    record.insert("rev".into(), Value::from(rev));
}

/// A list of field changes for one record; `None` removes the field.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Patch(Vec<(String, Option<Value>)>);

impl Patch {
    /// An empty list.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets a field; a later change to the same field replaces this one.
    #[must_use]
    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.put(key, Some(value.into()));
        self
    }

    /// Removes a field.
    #[must_use]
    pub fn without(mut self, key: &str) -> Self {
        self.put(key, None);
        self
    }

    /// Removes every one of the fields.
    #[must_use]
    pub fn without_all(mut self, keys: &[&str]) -> Self {
        for key in keys {
            self.put(key, None);
        }
        self
    }

    fn put(&mut self, key: &str, value: Option<Value>) {
        match self.0.iter_mut().find(|(k, _)| k == key) {
            Some(entry) => entry.1 = value,
            None => self.0.push((key.to_owned(), value)),
        }
    }

    /// Lets the changes of `other` win over this list.
    pub fn merge(&mut self, other: Patch) {
        for (key, value) in other.0 {
            self.put(&key, value);
        }
    }

    /// The changes in the order they were made.
    #[must_use]
    pub fn entries(&self) -> &[(String, Option<Value>)] {
        &self.0
    }

    /// Writes the changes onto a record.
    pub fn apply_to(&self, record: &mut Record) {
        for (key, value) in &self.0 {
            match value {
                Some(v) => {
                    record.insert(key.clone(), v.clone());
                }
                None => {
                    record.shift_remove(key);
                }
            }
        }
    }
}

/// The changes decided so far for the records of one board, by record id.
#[derive(Debug, Default)]
pub struct Patches(Vec<(String, Patch)>);

impl Patches {
    /// Adds changes for a record on top of what is there.
    pub fn add(&mut self, id: &str, patch: Patch) {
        match self.0.iter_mut().find(|(i, _)| i == id) {
            Some(entry) => entry.1.merge(patch),
            None => self.0.push((id.to_owned(), patch)),
        }
    }

    /// The record as it will be once the changes are written.
    #[must_use]
    pub fn view(&self, record: &Record) -> Record {
        let mut copy = record.clone();
        if let Some((_, patch)) = self.0.iter().find(|(i, _)| i == id_of(record)) {
            patch.apply_to(&mut copy);
        }
        copy
    }

    /// Whether nothing is to be written.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The records to change and their changes.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Patch)> {
        self.0.iter().map(|(id, patch)| (id.as_str(), patch))
    }
}
