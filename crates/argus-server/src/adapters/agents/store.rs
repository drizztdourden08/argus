//! The boards as the sub-agent services see them: the projects, the agents and threads of the
//! exported copy, and a write under the board lock on the project's queue.

use std::path::PathBuf;

use argus_agents::board::{put_back, records};
use argus_agents::record::{Record, filled};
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

fn board_of(root: &Value) -> Board {
    Board {
        agents: records(root, "agents"),
        threads: records(root, "threads"),
        items: Vec::new(),
    }
}

/// The agents of a board that name a transcript file; only those records are copied, never the
/// rest of the shared board.
fn transcript_agents_of(root: &Value) -> Vec<Record> {
    let Some(docs) = root.get("agents").and_then(Value::as_object) else {
        return Vec::new();
    };
    docs.values()
        .filter_map(Value::as_object)
        .filter(|record| filled(record, "transcriptFile").is_some())
        .cloned()
        .collect()
}

/// The board of a write: the items too, which the cheap snapshot leaves out.
fn write_board_of(root: &Value) -> Board {
    Board {
        items: records(root, "items"),
        ..board_of(root)
    }
}

/// The documents of `after` that are not as they were in `before`.
fn changed(before: &[Record], after: &[Record]) -> Vec<Record> {
    let differs = |doc: &&Record| !before.iter().any(|b| b == *doc);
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
        self.boards.board(key).map(|b| board_of(&b))
    }

    fn transcript_agents(&self, key: &str) -> Vec<Record> {
        self.boards
            .board(key)
            .map(|b| transcript_agents_of(&b))
            .unwrap_or_default()
    }

    fn write(&self, key: &str, change: &mut dyn FnMut(&mut Board)) -> Result<(), AgentsError> {
        let job = with_board_async(&self.home, key, LockWait::default(), |root| {
            let before = write_board_of(root);
            let mut board = before.clone();
            change(&mut board);
            put_back(root, "agents", &changed(&before.agents, &board.agents));
            put_back(root, "threads", &changed(&before.threads, &board.threads));
            put_back(root, "items", &changed(&before.items, &board.items));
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
        let found = transcript_agents_of(&root);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["id"], "A-1");
    }

    #[test]
    fn a_board_without_agents_gives_none() {
        assert_eq!(transcript_agents_of(&json!({})).len(), 0);
    }
}
