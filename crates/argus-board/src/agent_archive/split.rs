//! Splitting a parsed board: the live agents and the ones that ended lately stay in it, every
//! other ended agent goes to the archive.

use std::collections::HashMap;

use argus_core::clock::parse_ms;
use serde_json::Value;

use super::{AgentArchive, Brief, Entry, Record, slim_keys};
use crate::Board;

/// An agent that ended this long ago (milliseconds) or less stays in the board.
pub const GRACE_MS: i64 = 30 * 60 * 1000;

const ENDED_STATUS: [&str; 3] = ["done", "stopped", "failed"];

fn stamp_of(rec: &Value, key: &str) -> Option<i64> {
    rec.get(key).and_then(Value::as_str).and_then(parse_ms)
}

/// Whether the agent ended and did so more than the grace window before `now`. A record with no
/// readable end time stays in the board.
fn is_old_ended(rec: &Value, now: i64) -> bool {
    let ended = rec["status"]
        .as_str()
        .is_some_and(|s| ENDED_STATUS.contains(&s));
    let at = stamp_of(rec, "finishedAt").or_else(|| stamp_of(rec, "updatedAt"));
    ended && at.is_some_and(|ms| now - ms > GRACE_MS)
}

/// The record cut down to the keys a slim record keeps.
fn slim_of(rec: &Value) -> Record {
    slim_keys()
        .filter_map(|key| Some((key.to_owned(), rec.get(key)?.clone())))
        .collect()
}

/// The item an archived agent works on and its latest stamp, unless it is in the trash.
fn item_stamp(rec: &Value) -> Option<(&str, i64)> {
    let item = rec["item"].as_str().filter(|i| !i.is_empty())?;
    let trashed = rec["deletedAt"].as_str().is_some_and(|d| !d.is_empty());
    let latest = ["updatedAt", "createdAt", "finishedAt"]
        .iter()
        .filter_map(|key| stamp_of(rec, key))
        .max()
        .unwrap_or(0);
    (!trashed).then_some((item, latest))
}

#[derive(Default)]
struct Builder {
    entries: Vec<Entry>,
    last: HashMap<Box<str>, i64>,
}

impl Builder {
    fn add(&mut self, id: &str, rec: &Value) {
        if let Some((item, latest)) = item_stamp(rec) {
            let slot = self.last.entry(item.into()).or_insert(0);
            *slot = (*slot).max(latest);
        }
        let slim = serde_json::to_string(&slim_of(rec)).unwrap_or_default();
        self.entries.push(Entry {
            brief: Brief::of(id, rec),
            slim: slim.into(),
            raw: rec.to_string().into(),
        });
    }

    fn finish(mut self) -> AgentArchive {
        self.entries.shrink_to_fit();
        self.last.shrink_to_fit();
        AgentArchive::from_parts(self.entries, self.last)
    }
}

/// The board without its old ended agents, and those agents. `now` is epoch milliseconds.
#[must_use]
pub fn split(mut board: Board, now: i64) -> (Board, AgentArchive) {
    let Some(agents) = board.get_mut("agents").and_then(Value::as_object_mut) else {
        return (board, AgentArchive::default());
    };
    let all = std::mem::take(agents);
    let mut archive = Builder::default();
    for (id, rec) in all {
        if is_old_ended(&rec, now) {
            archive.add(&id, &rec);
        } else {
            agents.insert(id, rec);
        }
    }
    (board, archive.finish())
}

#[cfg(test)]
mod tests {
    use argus_core::clock::iso_from_ms;
    use serde_json::json;

    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn ago(ms: i64) -> String {
        iso_from_ms(NOW - ms)
    }

    fn board() -> Board {
        json!({
            "items": { "I-1": {} },
            "agents": {
                "A-1": { "id": "A-1", "status": "done", "item": "I-1", "finishedAt": ago(2 * GRACE_MS), "task": "old" },
                "A-2": { "id": "A-2", "status": "done", "finishedAt": ago(GRACE_MS / 2) },
                "A-3": { "id": "A-3", "status": "working", "updatedAt": ago(5 * GRACE_MS) },
                "A-4": { "id": "A-4", "status": "stopped", "item": "I-1", "updatedAt": ago(3 * GRACE_MS), "createdAt": ago(9 * GRACE_MS) },
                "A-5": { "id": "A-5", "status": "failed" }
            }
        })
    }

    #[test]
    fn an_old_ended_agent_leaves_the_board_and_a_live_or_recent_one_stays() {
        let (held, archive) = split(board(), NOW);
        let kept: Vec<&str> = held["agents"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(kept, vec!["A-2", "A-3", "A-5"]);
        assert!(archive.contains("A-1"));
        assert!(archive.contains("A-4"));
        assert_eq!(archive.len(), 2);
    }

    #[test]
    fn the_slim_record_keeps_the_reader_fields_and_the_whole_record_is_kept() {
        let (_, archive) = split(board(), NOW);
        let slim: Vec<_> = archive.slim().collect();
        assert_eq!(slim.len(), 2);
        assert_eq!(slim[0].1["task"], "old");
        assert_eq!(archive.whole("A-1").unwrap()["item"], "I-1");
        assert_eq!(archive.whole("A-9"), None);
    }

    #[test]
    fn the_latest_stamp_of_an_item_is_the_newest_archived_agent() {
        let (_, archive) = split(board(), NOW);
        assert_eq!(archive.last_for_item("I-1"), NOW - 2 * GRACE_MS);
        assert_eq!(archive.last_for_item("I-2"), 0);
    }

    #[test]
    fn every_archived_agent_has_a_brief_in_board_order() {
        let (_, archive) = split(board(), NOW);
        let briefs: Vec<(&str, Option<&str>)> = archive
            .briefs()
            .map(|b| (b.id(), b.text("status")))
            .collect();
        assert_eq!(
            briefs,
            vec![("A-1", Some("done")), ("A-4", Some("stopped"))]
        );
    }

    #[test]
    fn the_held_board_and_the_archive_restore_the_board_before_the_split() {
        let (mut held, archive) = split(board(), NOW);
        archive.restore_into(&mut held);
        let before = board();
        for id in ["A-1", "A-2", "A-3", "A-4", "A-5"] {
            assert_eq!(held["agents"][id], before["agents"][id]);
        }
    }

    #[test]
    fn a_board_without_agents_splits_to_an_empty_archive() {
        let (held, archive) = split(json!({ "items": {} }), NOW);
        assert_eq!(held, json!({ "items": {} }));
        assert_eq!(archive.len(), 0);
    }
}
