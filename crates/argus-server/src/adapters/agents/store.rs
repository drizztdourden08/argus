//! The boards as the sub-agent services see them: the projects, the agents and threads of the
//! exported copy, and a write under the board lock on the project's queue.

use std::collections::HashMap;
use std::path::PathBuf;

use argus_agents::board::{put_back, records};
use argus_agents::record::{Record, filled, id_of, slim};
use argus_agents::{AgentsError, Board, BoardStore};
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

fn board_of(root: &Value, whole: &dyn Fn(&Record) -> bool) -> Board {
    Board {
        agents: agents_of(root, whole),
        threads: records(root, "threads"),
        items: Vec::new(),
    }
}

/// The agents of a board that name a transcript file and that `keep` accepts; only those records
/// are copied, never the rest of the shared board.
fn transcript_agents_of(root: &Value, keep: &dyn Fn(&Record) -> bool) -> Vec<Record> {
    let Some(docs) = root.get("agents").and_then(Value::as_object) else {
        return Vec::new();
    };
    docs.values()
        .filter_map(Value::as_object)
        .filter(|record| filled(record, "transcriptFile").is_some() && keep(record))
        .cloned()
        .collect()
}

/// The board of a write: the items too, which the cheap snapshot leaves out.
fn write_board_of(root: &Value) -> Board {
    Board {
        items: records(root, "items"),
        ..board_of(root, &|_| true)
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
        self.boards.board(key).map(|b| board_of(&b, whole))
    }

    fn transcript_agents(&self, key: &str, keep: &dyn Fn(&Record) -> bool) -> Vec<Record> {
        self.boards
            .board(key)
            .map(|b| transcript_agents_of(&b, keep))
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
        let found = transcript_agents_of(&root, &|_| true);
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
        let found = transcript_agents_of(&root, &|a| id_of(a) == "A-2");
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
        let board = board_of(&root, &|a| a["status"] == "working");
        let by_id = |id: &str| board.agents.iter().find(|a| id_of(a) == id).unwrap();
        assert_eq!(by_id("A-1").get("result"), None);
        assert_eq!(by_id("A-1")["transcriptFile"], "a");
        assert_eq!(by_id("A-2")["result"], "kept");
    }

    #[test]
    fn a_board_without_agents_gives_none() {
        assert_eq!(transcript_agents_of(&json!({}), &|_| true).len(), 0);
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
