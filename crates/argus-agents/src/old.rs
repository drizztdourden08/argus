//! The agents of a board that a pass reads only for a few fields: the ones its `whole` filter
//! refused. They stay outside [`Board::agents`](crate::Board::agents), so a pass over a board of
//! thousands of ended agents copies none of them: either the archive of the exported board, read
//! through its typed briefs, or the records a write moved out of the board file and puts back.

use crate::record::{Fields, Record, slim};
use argus_board::agent_archive::AgentArchive;
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Debug, Clone, Default)]
enum Source {
    #[default]
    Empty,
    Archive(Arc<AgentArchive>),
    Docs(Map<String, Value>),
}

/// The agents of a board left out of its `agents` list, readable by field and copied on demand.
#[derive(Debug, Clone, Default)]
pub struct OldAgents {
    source: Source,
    /// The ids of the source that are in the board's `agents` list already.
    held: HashSet<String>,
}

impl OldAgents {
    /// The archived agents of an exported board, but for the ids in `held`.
    #[must_use]
    pub fn from_archive(archive: Arc<AgentArchive>, held: HashSet<String>) -> Self {
        OldAgents {
            source: Source::Archive(archive),
            held,
        }
    }

    /// The `agents` collection of a board file, by id, but for the ids in `held`.
    /// [`Self::into_docs`] gives the collection back.
    #[must_use]
    pub fn from_docs(docs: Map<String, Value>, held: HashSet<String>) -> Self {
        OldAgents {
            source: Source::Docs(docs),
            held,
        }
    }

    /// Every old agent, in board order. Nothing is parsed or copied.
    pub fn iter(&self) -> Box<dyn Iterator<Item = &dyn Fields> + '_> {
        let held = &self.held;
        match &self.source {
            Source::Empty => Box::new(std::iter::empty()),
            Source::Archive(archive) => Box::new(
                archive
                    .briefs()
                    .filter(move |b| !held.contains(b.id()))
                    .map(|b| b as &dyn Fields),
            ),
            Source::Docs(docs) => Box::new(
                docs.iter()
                    .filter(move |(id, _)| !held.contains(id.as_str()))
                    .filter_map(|(_, doc)| doc.as_object())
                    .map(|r| r as &dyn Fields),
            ),
        }
    }

    /// Whether there is no old agent.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }

    /// An old agent cut down to [`crate::record::ENDED_KEYS`].
    #[must_use]
    pub fn slim(&self, id: &str) -> Option<Record> {
        if self.held.contains(id) {
            return None;
        }
        match &self.source {
            Source::Empty => None,
            Source::Archive(archive) => archive.slim_of(id).map(|r| slim(&r)),
            Source::Docs(docs) => docs.get(id)?.as_object().map(slim),
        }
    }

    /// An old agent copied whole, now counted as held: the caller puts it in the board's list.
    pub fn take_whole(&mut self, id: &str) -> Option<Record> {
        if self.held.contains(id) {
            return None;
        }
        let whole = match &self.source {
            Source::Empty => None,
            Source::Archive(archive) => archive.whole(id),
            Source::Docs(docs) => docs.get(id)?.as_object().cloned(),
        }?;
        self.held.insert(id.to_owned());
        Some(whole)
    }

    /// The collection given to [`Self::from_docs`], as it was.
    #[must_use]
    pub fn into_docs(self) -> Option<Map<String, Value>> {
        match self.source {
            Source::Docs(docs) => Some(docs),
            Source::Empty | Source::Archive(_) => None,
        }
    }
}

impl<'a> IntoIterator for &'a OldAgents {
    type Item = &'a dyn Fields;
    type IntoIter = Box<dyn Iterator<Item = &'a dyn Fields> + 'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn docs() -> Map<String, Value> {
        let root = json!({
            "A-1": { "id": "A-1", "status": "done", "thread": "t", "task": "long", "result": "r" },
            "A-2": { "id": "A-2", "status": "working" }
        });
        root.as_object().cloned().unwrap()
    }

    #[test]
    fn a_held_agent_is_not_old_and_the_rest_reads_by_field() {
        let held = HashSet::from(["A-2".to_owned()]);
        let old = OldAgents::from_docs(docs(), held);
        let ids: Vec<&str> = old.iter().filter_map(|a| a.text("id")).collect();
        assert_eq!(ids, vec!["A-1"]);
        assert_eq!(old.slim("A-2"), None);
        let slim = old.slim("A-1").unwrap();
        assert_eq!(slim["task"], "long");
        assert_eq!(slim.get("result"), None);
    }

    #[test]
    fn an_agent_taken_whole_leaves_the_old_ones_and_the_docs_come_back_as_they_were() {
        let mut old = OldAgents::from_docs(docs(), HashSet::new());
        assert_eq!(old.take_whole("A-1").unwrap()["result"], "r");
        assert_eq!(old.take_whole("A-1"), None);
        assert_eq!(old.iter().count(), 1);
        assert_eq!(old.into_docs(), Some(docs()));
    }

    #[test]
    fn archived_agents_read_through_their_briefs() {
        let root = json!({ "agents": {
            "A-1": { "id": "A-1", "status": "done", "finishedAt": "2020-01-01T00:00:00.000Z",
                     "transcriptFile": "a", "result": "long" }
        }});
        let (_, archive) = argus_board::agent_archive::split(root, 1_800_000_000_000);
        let old = OldAgents::from_archive(Arc::new(archive), HashSet::new());
        let files: Vec<&str> = old
            .iter()
            .filter_map(|a| a.text("transcriptFile"))
            .collect();
        assert_eq!(files, vec!["a"]);
        assert_eq!(old.slim("A-1").unwrap().get("result"), None);
        assert_eq!(OldAgents::default().iter().count(), 0);
    }
}
