//! The boards as the sub-agent services see them: the projects, the agents and threads of the
//! exported copy, and a write under the board lock on the project's queue.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use argus_agents::board::{put_back, records};
use argus_agents::old::OldAgents;
use argus_agents::record::{Fields, Record, filled_of, id_of, slim};
use argus_agents::{AgentsError, Board, BoardStore};
use argus_board::agent_archive::AgentArchive;
use argus_board::roles;
use argus_board::store::{LockWait, with_board_async};
use argus_sync::ScopeQueue;
use serde_json::Value;
use tokio::runtime::Handle;

use crate::boards::BoardReader;

/// The boards of the sync service, written with the lock the CLI uses.
pub struct AgentBoards {
    boards: BoardReader,
    home: PathBuf,
    queue: ScopeQueue,
    runtime: Handle,
}

impl AgentBoards {
    /// Boards read through `boards` and written under `home`. A write blocks the calling
    /// thread, which must not belong to the runtime's workers: the services run on blocking
    /// threads.
    #[must_use]
    pub fn new(boards: BoardReader, home: PathBuf, queue: ScopeQueue, runtime: Handle) -> Self {
        AgentBoards {
            boards,
            home,
            queue,
            runtime,
        }
    }
}

/// A filter over the fields of an agent: a record, or the brief of an archived one.
type Filter<'a> = &'a dyn Fn(&dyn Fields) -> bool;

/// The agents of a board: the ones `whole` accepts copied as they are, the rest cut down to the
/// fields a pass reads from an ended record.
fn agents_of(root: &Value, whole: Filter) -> Vec<Record> {
    let Some(docs) = root.get("agents").and_then(Value::as_object) else {
        return Vec::new();
    };
    docs.values()
        .filter_map(Value::as_object)
        .map(|agent| {
            if whole(agent) {
                agent.clone()
            } else {
                slim(agent)
            }
        })
        .collect()
}

/// The board of a view: the agents of the exported board as [`agents_of`] gives them, the
/// archived agents `whole` accepts copied whole, and the other archived agents left in the
/// archive as the old agents of the board, read by their briefs and never parsed.
fn board_of(root: &Value, archive: &Arc<AgentArchive>, whole: Filter) -> Board {
    let mut agents = agents_of(root, whole);
    let mut held = HashSet::new();
    for brief in archive.briefs().filter(|b| whole(*b)) {
        if let Some(record) = archive.whole(brief.id()) {
            agents.push(record);
            held.insert(brief.id().to_owned());
        }
    }
    Board {
        agents,
        threads: records(root, "threads"),
        items: Vec::new(),
        old: OldAgents::from_archive(Arc::clone(archive), held),
    }
}

/// The agents of a board that name a transcript file and that `keep` accepts; only those records
/// are copied, never the rest of the shared board. An archived agent is judged by its brief.
fn transcript_agents_of(root: &Value, archive: &AgentArchive, keep: Filter) -> Vec<Record> {
    let wanted = |agent: &dyn Fields| filled_of(agent, "transcriptFile").is_some() && keep(agent);
    let held = root
        .get("agents")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|docs| docs.values().filter_map(Value::as_object))
        .filter(|record| wanted(*record))
        .cloned();
    let old = archive
        .briefs()
        .filter(|brief| wanted(*brief))
        .filter_map(|brief| archive.whole(brief.id()));
    held.chain(old).collect()
}

/// Runs `change` on a board file. The agents `whole` accepts, the threads and the items are
/// copied; the other agents stay as they are, lent to the board as its old agents and copied only
/// when `change` patches one. The agents collection goes back to the file untouched, then every
/// document `change` altered is set by id.
fn write_in(root: &mut Value, whole: Filter, change: &mut dyn FnMut(&mut Board)) {
    let docs = root
        .get_mut("agents")
        .and_then(Value::as_object_mut)
        .map(std::mem::take)
        .unwrap_or_default();
    let mut agents = Vec::new();
    let mut held = HashSet::new();
    for (id, doc) in &docs {
        let Some(agent) = doc.as_object() else {
            continue;
        };
        if whole(agent) {
            agents.push(agent.clone());
            held.insert(id.clone());
        }
    }
    let mut board = Board {
        agents,
        threads: records(root, "threads"),
        items: records(root, "items"),
        old: OldAgents::from_docs(docs, held),
    };
    change(&mut board);
    let docs = std::mem::take(&mut board.old).into_docs();
    let slot = root.get_mut("agents").and_then(Value::as_object_mut);
    if let (Some(docs), Some(slot)) = (docs, slot) {
        *slot = docs;
    }
    for (name, after) in [
        ("agents", &board.agents),
        ("threads", &board.threads),
        ("items", &board.items),
    ] {
        let patched = changed(root, name, after);
        put_back(root, name, &patched);
    }
}

/// The documents of `after` that are not as the collection `name` of `root` holds them, found by
/// id in one pass over the stored records.
fn changed(root: &Value, name: &str, after: &[Record]) -> Vec<Record> {
    let stored: HashMap<&str, &Record> = root
        .get(name)
        .and_then(Value::as_object)
        .map(|docs| docs.values().filter_map(Value::as_object))
        .into_iter()
        .flatten()
        .map(|doc| (id_of(doc), doc))
        .collect();
    let differs = |doc: &&Record| stored.get(id_of(doc)).is_none_or(|kept| *kept != *doc);
    after.iter().filter(differs).cloned().collect()
}

impl BoardStore for AgentBoards {
    fn overlord_key(&self) -> String {
        roles::overlord_key(&self.home)
    }

    fn projects(&self) -> Vec<String> {
        self.boards.projects().into_iter().map(|p| p.key).collect()
    }

    fn snapshot(&self, key: &str) -> Option<Board> {
        self.view(key, &|_| true)
    }

    fn view(&self, key: &str, whole: Filter) -> Option<Board> {
        let (board, archive) = self.boards.board_with_archive(key)?;
        Some(board_of(&board, &archive, whole))
    }

    fn transcript_agents(&self, key: &str, keep: Filter) -> Vec<Record> {
        self.boards
            .board_with_archive(key)
            .map(|(board, archive)| transcript_agents_of(&board, &archive, keep))
            .unwrap_or_default()
    }

    fn write(&self, key: &str, change: &mut dyn FnMut(&mut Board)) -> Result<(), AgentsError> {
        self.write_view(key, &|_| true, change)
    }

    fn write_view(
        &self,
        key: &str,
        whole: Filter,
        change: &mut dyn FnMut(&mut Board),
    ) -> Result<(), AgentsError> {
        let job = with_board_async(&self.home, key, LockWait::default(), |root| {
            write_in(root, whole, change);
            Ok(())
        });
        self.runtime
            .block_on(self.queue.run(key, job))
            .map_err(|e| AgentsError::Board(key.to_owned(), e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_agents_with_a_transcript_file_are_taken() {
        let root = json!({
            "agents": {
                "A-1": { "id": "A-1", "transcriptFile": "a.jsonl" },
                "A-2": { "id": "A-2", "transcriptFile": "" },
                "A-3": { "id": "A-3" }
            },
            "threads": { "T-1": { "id": "T-1" } }
        });
        let found = transcript_agents_of(&root, &AgentArchive::default(), &|_| true);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["id"], "A-1");
    }

    #[test]
    fn an_agent_the_filter_refuses_is_not_copied() {
        let root = json!({
            "agents": {
                "A-1": { "id": "A-1", "transcriptFile": "a.jsonl" },
                "A-2": { "id": "A-2", "transcriptFile": "b.jsonl" }
            }
        });
        let found = transcript_agents_of(&root, &AgentArchive::default(), &|a| {
            a.text("id") == Some("A-2")
        });
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["id"], "A-2");
    }

    #[test]
    fn an_ended_agent_keeps_only_the_fields_a_pass_reads() {
        let root = json!({
            "agents": {
                "A-1": { "id": "A-1", "status": "done", "transcriptFile": "a", "result": "long", "note": "n" },
                "A-2": { "id": "A-2", "status": "working", "result": "kept" }
            }
        });
        let board = board_of(&root, &Arc::default(), &|a| {
            a.text("status") == Some("working")
        });
        let by_id = |id: &str| board.agents.iter().find(|a| id_of(a) == id).unwrap();
        assert_eq!(by_id("A-1").get("result"), None);
        assert_eq!(by_id("A-1")["transcriptFile"], "a");
        assert_eq!(by_id("A-2")["result"], "kept");
    }

    fn archived() -> (Value, Arc<AgentArchive>) {
        let root = json!({
            "agents": {
                "A-1": { "id": "A-1", "status": "done", "finishedAt": "2020-01-01T00:00:00.000Z",
                         "transcriptFile": "a", "result": "long", "items": ["I-1"] },
                "A-2": { "id": "A-2", "status": "working", "transcriptFile": "b" }
            }
        });
        let (held, archive) = argus_board::agent_archive::split(root, 1_800_000_000_000);
        (held, Arc::new(archive))
    }

    #[test]
    fn an_archived_agent_stays_old_unless_asked_whole() {
        let (held, archive) = archived();
        let view = board_of(&held, &archive, &|a| a.text("status") == Some("working"));
        assert_eq!(view.agents.len(), 1);
        assert_eq!(view.agents[0]["id"], "A-2");
        let ids: Vec<&str> = view.old.iter().filter_map(|a| a.text("id")).collect();
        assert_eq!(ids, vec!["A-1"]);
        let old = view.old.slim("A-1").unwrap();
        assert_eq!(old.get("result"), None);
        assert_eq!(old.get("items"), None);
        assert_eq!(old["transcriptFile"], "a");
        let all = board_of(&held, &archive, &|_| true);
        assert_eq!(all.old.iter().count(), 0);
        let old = all.agents.iter().find(|a| id_of(a) == "A-1").unwrap();
        assert_eq!(old["result"], "long");
    }

    #[test]
    fn an_archived_agent_with_a_transcript_is_taken_when_the_filter_accepts_it() {
        let (held, archive) = archived();
        let found = transcript_agents_of(&held, &archive, &|a| a.text("id") == Some("A-1"));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["result"], "long");
        assert_eq!(transcript_agents_of(&held, &archive, &|_| true).len(), 2);
    }

    #[test]
    fn a_board_without_agents_gives_none() {
        assert_eq!(
            transcript_agents_of(&json!({}), &AgentArchive::default(), &|_| true).len(),
            0
        );
    }

    #[test]
    fn one_patched_agent_among_many_is_the_only_one_written() {
        let docs: Vec<Value> = (0..2561)
            .map(|n| json!({ "id": format!("A-{n}"), "status": "running" }))
            .collect();
        let mut root = json!({ "agents": {} });
        for doc in &docs {
            root["agents"][doc["id"].as_str().unwrap()] = doc.clone();
        }
        let mut after = records(&root, "agents");
        after[1200].insert("status".to_owned(), json!("done"));
        let patched = changed(&root, "agents", &after);
        assert_eq!(patched.len(), 1);
        assert_eq!(patched[0]["id"], "A-1200");
        assert_eq!(changed(&root, "agents", &records(&root, "agents")).len(), 0);
    }

    #[test]
    fn a_new_record_counts_as_changed() {
        let root = json!({ "threads": { "T-1": { "id": "T-1" } } });
        let after = vec![
            json!({ "id": "T-1" }).as_object().cloned().unwrap(),
            json!({ "id": "T-2" }).as_object().cloned().unwrap(),
        ];
        let patched = changed(&root, "threads", &after);
        assert_eq!(patched.len(), 1);
        assert_eq!(patched[0]["id"], "T-2");
    }

    fn file() -> Value {
        json!({
            "agents": {
                "A-1": { "id": "A-1", "status": "done", "result": "long", "note": "n" },
                "A-2": { "id": "A-2", "status": "working" },
                "A-3": { "id": "A-3", "status": "done", "result": "kept" }
            },
            "threads": { "T-1": { "id": "T-1" } },
            "items": { "I-1": { "id": "I-1" } }
        })
    }

    #[test]
    fn a_write_copies_only_the_agents_asked_whole_and_leaves_the_file_as_it_was() {
        let mut root = file();
        let mut seen = Vec::new();
        write_in(
            &mut root,
            &|a| a.text("status") == Some("working"),
            &mut |board| {
                seen.extend(board.agents.iter().map(|a| id_of(a).to_owned()));
                let old = board.old.iter().filter_map(|a| a.text("id"));
                seen.extend(old.map(str::to_owned));
                assert_eq!(board.items.len(), 1);
            },
        );
        assert_eq!(seen, vec!["A-2", "A-1", "A-3"]);
        assert_eq!(root, file());
    }

    #[test]
    fn an_old_agent_a_write_patches_is_written_whole_in_its_place() {
        let mut root = file();
        write_in(&mut root, &|_| false, &mut |board| {
            let agent = board.agent_mut_or_old("A-1").unwrap();
            agent.insert("note".to_owned(), json!("closed"));
        });
        let mut expected = file();
        expected["agents"]["A-1"]["note"] = json!("closed");
        assert_eq!(root, expected);
        let agents = root["agents"].as_object().unwrap();
        let ids: Vec<&str> = agents.keys().map(String::as_str).collect();
        assert_eq!(ids, vec!["A-1", "A-2", "A-3"]);
    }
}
