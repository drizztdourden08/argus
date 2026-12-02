//! The boards as the sub-agent services see them: the projects, the agents and threads of the
//! exported copy, and a write under the board lock on the project's queue.

use std::collections::HashMap;
use std::path::PathBuf;

use argus_agents::board::{put_back, records};
use argus_agents::record::{Record, filled, id_of, slim};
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

/// The agents of a board: the ones `whole` accepts copied as they are, the rest cut down to the
/// fields a pass reads from an ended record.
fn agents_of(root: &Value, whole: &dyn Fn(&Record) -> bool) -> Vec<Record> {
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

/// The archived agents: each one whole when `whole` accepts its slim record, else the slim
/// record cut down to the fields a pass reads from an ended record.
fn archived_of(archive: &AgentArchive, whole: &dyn Fn(&Record) -> bool) -> Vec<Record> {
    archive
        .slim()
        .map(|(id, record)| {
            if whole(&record) {
                archive.whole(id).unwrap_or(record)
            } else {
                slim(&record)
            }
        })
        .collect()
}

fn board_of(root: &Value, archive: &AgentArchive, whole: &dyn Fn(&Record) -> bool) -> Board {
    let mut agents = agents_of(root, whole);
    agents.extend(archived_of(archive, whole));
    Board {
        agents,
        threads: records(root, "threads"),
        items: Vec::new(),
    }
}

/// The agents of a board that name a transcript file and that `keep` accepts; only those records
/// are copied, never the rest of the shared board.
fn transcript_agents_of(
    root: &Value,
    archive: &AgentArchive,
    keep: &dyn Fn(&Record) -> bool,
) -> Vec<Record> {
    let wanted = |record: &Record| filled(record, "transcriptFile").is_some() && keep(record);
    let held = root
        .get("agents")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|docs| docs.values().filter_map(Value::as_object))
        .filter(|record| wanted(record))
        .cloned();
    let old = archive
        .slim()
        .filter(|(_, record)| wanted(record))
        .filter_map(|(id, _)| archive.whole(id));
    held.chain(old).collect()
}

/// The board of a write: the items too, which the cheap snapshot leaves out.
fn write_board_of(root: &Value) -> Board {
    Board {
        items: records(root, "items"),
        ..board_of(root, &AgentArchive::default(), &|_| true)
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

    fn view(&self, key: &str, whole: &dyn Fn(&Record) -> bool) -> Option<Board> {
        let (board, archive) = self.boards.board_with_archive(key)?;
        Some(board_of(&board, &archive, whole))
    }

    fn transcript_agents(&self, key: &str, keep: &dyn Fn(&Record) -> bool) -> Vec<Record> {
        self.boards
            .board_with_archive(key)
            .map(|(board, archive)| transcript_agents_of(&board, &archive, keep))
            .unwrap_or_default()
    }

    fn write(&self, key: &str, change: &mut dyn FnMut(&mut Board)) -> Result<(), AgentsError> {
        let job = with_board_async(&self.home, key, LockWait::default(), |root| {
            let mut board = write_board_of(root);
            change(&mut board);
            for (name, after) in [
                ("agents", &board.agents),
                ("threads", &board.threads),
                ("items", &board.items),
            ] {
                let patched = changed(root, name, after);
                put_back(root, name, &patched);
            }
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
        let found = transcript_agents_of(&root, &AgentArchive::default(), &|a| id_of(a) == "A-2");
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
        let board = board_of(&root, &AgentArchive::default(), &|a| {
            a["status"] == "working"
        });
        let by_id = |id: &str| board.agents.iter().find(|a| id_of(a) == id).unwrap();
        assert_eq!(by_id("A-1").get("result"), None);
        assert_eq!(by_id("A-1")["transcriptFile"], "a");
        assert_eq!(by_id("A-2")["result"], "kept");
    }

    fn archived() -> (Value, AgentArchive) {
        let root = json!({
            "agents": {
                "A-1": { "id": "A-1", "status": "done", "finishedAt": "2020-01-01T00:00:00.000Z",
                         "transcriptFile": "a", "result": "long", "items": ["I-1"] },
                "A-2": { "id": "A-2", "status": "working", "transcriptFile": "b" }
            }
        });
        argus_board::agent_archive::split(root, 1_800_000_000_000)
    }

    #[test]
    fn an_archived_agent_joins_the_board_slim_and_whole_when_asked() {
        let (held, archive) = archived();
        let slimmed = board_of(&held, &archive, &|a| a["status"] == "working");
        assert_eq!(slimmed.agents.len(), 2);
        let old = slimmed.agents.iter().find(|a| id_of(a) == "A-1").unwrap();
        assert_eq!(old.get("result"), None);
        assert_eq!(old.get("items"), None);
        assert_eq!(old["transcriptFile"], "a");
        let all = board_of(&held, &archive, &|_| true);
        let old = all.agents.iter().find(|a| id_of(a) == "A-1").unwrap();
        assert_eq!(old["result"], "long");
    }

    #[test]
    fn an_archived_agent_with_a_transcript_is_taken_when_the_filter_accepts_it() {
        let (held, archive) = archived();
        let found = transcript_agents_of(&held, &archive, &|a| id_of(a) == "A-1");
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
}
