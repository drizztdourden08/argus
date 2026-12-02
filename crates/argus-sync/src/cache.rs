//! What the last export of a key left in the store: one 64-bit hash per built doc, kept per
//! collection, the board it came from, a hash per input section of it and the stamp of the file text that board was parsed
//! from. The next export sends the store only the docs whose hash moved and a delete for each id
//! the board no longer builds. An export that rebuilt only some collections carries the hashes
//! of the others over. The store keeps its own hash gate behind this one.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use argus_board::Board;
use argus_board::agent_archive::AgentArchive;
use argus_board::sync::INPUT_SECTIONS;
use argus_core::{Coll, DocChange, DocOp};
use serde_json::Value;

use crate::read::Stamp;

/// A doc by collection and id.
pub(crate) type DocKey = (Coll, String);

/// A hash per built doc of one collection, by id.
pub(crate) type CollHashes = HashMap<String, u64>;

/// The hashes of every collection. A collection that was not rebuilt shares its map with the
/// export before.
pub(crate) type Hashes = HashMap<Coll, Arc<CollHashes>>;

/// Every this many incremental exports a debug build checks the result against a full replace.
pub(crate) const AUDIT_EVERY: u32 = 50;

/// An unchanged board is skipped only this long after it was built: some docs (the launcher
/// usage window) read the clock.
pub(crate) const MAX_SKIP_AGE: Duration = Duration::from_secs(15);

/// The last export of one key.
pub(crate) struct KeyCache {
    pub hashes: Hashes,
    pub board: Arc<Board>,
    /// The old ended agents the export took out of `board`. Their docs are in the store and in
    /// `hashes`; an export that builds from `board` alone leaves them be.
    pub archive: Arc<AgentArchive>,
    /// What the export decides "changed" by, so it does not need `board` for that.
    pub sums: Sums,
    pub incremental: u32,
    /// The overlay generation the docs were built at.
    pub generation: u64,
    pub built: Instant,
    /// The stamp of the file text `board` was parsed from (or is equal to); none for a board
    /// that was not read from its file or that reads the clock as it is parsed.
    pub stamp: Option<Stamp>,
}

/// A 64-bit structural hash of a board: one of the whole board, one per input section (the
/// sections the collections read, see `INPUT_SECTIONS`). Equal content gives equal sums however
/// the board is held; a section that is missing has no entry, which is not the same as null.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sums {
    whole: u64,
    sections: HashMap<&'static str, u64>,
}

impl Sums {
    /// Walks the board once: each top-level section is hashed once and feeds both the whole
    /// hash and its own entry.
    pub(crate) fn of(board: &Board) -> Self {
        let Some(map) = board.as_object() else {
            return Sums {
                whole: hash_doc(board),
                sections: HashMap::new(),
            };
        };
        let mut whole = DefaultHasher::new();
        map.len().hash(&mut whole);
        let mut sections = HashMap::new();
        for (name, part) in map {
            let h = hash_doc(part);
            (name, h).hash(&mut whole);
            if let Some(known) = INPUT_SECTIONS.iter().find(|n| **n == name.as_str()) {
                sections.insert(*known, h);
            }
        }
        Sums {
            whole: whole.finish(),
            sections,
        }
    }

    /// Whether the section differs between the two boards.
    pub(crate) fn moved(&self, other: &Sums, name: &str) -> bool {
        self.sections.get(name) != other.sections.get(name)
    }
}

/// What an export has to send the store.
pub(crate) struct Diff {
    /// The docs that are new or changed, plus any non-set change as it came.
    pub send: Vec<DocChange>,
    /// The ids the last export had and this one does not.
    pub removed: Vec<DocKey>,
    /// The hash of every doc built now, or kept from the export before.
    pub hashes: Hashes,
}

/// How many docs the hashes cover.
pub(crate) fn total(hashes: &Hashes) -> usize {
    hashes.values().map(|c| c.len()).sum()
}

fn hash_value<H: Hasher>(v: &Value, h: &mut H) {
    match v {
        Value::Null => 0u8.hash(h),
        Value::Bool(b) => (1u8, b).hash(h),
        Value::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => (2u8, i).hash(h),
            (None, Some(u)) => (3u8, u).hash(h),
            _ => (4u8, n.as_f64().map(f64::to_bits)).hash(h),
        },
        Value::String(s) => (5u8, s).hash(h),
        Value::Array(a) => {
            (6u8, a.len()).hash(h);
            for x in a {
                hash_value(x, h);
            }
        }
        Value::Object(o) => {
            (7u8, o.len()).hash(h);
            for (k, x) in o {
                k.hash(h);
                hash_value(x, h);
            }
        }
    }
}

/// A structural 64-bit hash of a doc.
pub(crate) fn hash_doc(v: &Value) -> u64 {
    let mut h = DefaultHasher::new();
    hash_value(v, &mut h);
    h.finish()
}

/// Splits the docs just built into what the store has to hear. With no `prev` (the first export
/// of a key since start) every doc is sent and nothing is removed. `scope` names the
/// collections the docs were built for: only those can lose an id, and the others keep their
/// hashes from `prev`. With no `scope` the docs are the whole board. The docs of the agents in
/// `archived` are not among `docs` when the board they were built from lacks them: such a doc
/// keeps its hash and is neither sent nor removed.
pub(crate) fn diff(
    prev: Option<&Hashes>,
    docs: Vec<DocChange>,
    scope: Option<&[Coll]>,
    archived: &AgentArchive,
) -> Diff {
    let mut fresh: HashMap<Coll, CollHashes> = HashMap::new();
    let mut send = Vec::new();
    for doc in docs {
        let Some(data) = doc.data.as_ref().filter(|_| doc.op == DocOp::Set) else {
            send.push(doc);
            continue;
        };
        let hash = hash_doc(data);
        let had = prev
            .and_then(|p| p.get(&doc.coll))
            .and_then(|c| c.get(&doc.id));
        let same = had == Some(&hash);
        fresh
            .entry(doc.coll)
            .or_default()
            .insert(doc.id.clone(), hash);
        if !same {
            send.push(doc);
        }
    }
    let (hashes, removed) = settle(prev, fresh, scope, archived);
    Diff {
        send,
        removed,
        hashes,
    }
}

/// The hashes after the export, and the ids that vanished from the rebuilt collections.
fn settle(
    prev: Option<&Hashes>,
    mut fresh: HashMap<Coll, CollHashes>,
    scope: Option<&[Coll]>,
    archived: &AgentArchive,
) -> (Hashes, Vec<DocKey>) {
    let none = Hashes::new();
    let prev = prev.unwrap_or(&none);
    let rebuilt: HashSet<Coll> = match scope {
        Some(colls) => colls.iter().copied().collect(),
        None => prev.keys().chain(fresh.keys()).copied().collect(),
    };
    let mut hashes: Hashes = prev
        .iter()
        .filter(|(coll, _)| !rebuilt.contains(*coll))
        .map(|(coll, kept)| (*coll, Arc::clone(kept)))
        .collect();
    let mut removed = Vec::new();
    for coll in rebuilt {
        let mut now = fresh.remove(&coll).unwrap_or_default();
        if let Some(old) = prev.get(&coll) {
            if coll == Coll::Agents {
                carry_archived(old, &mut now, archived);
            }
            let gone = old.keys().filter(|id| !now.contains_key(*id));
            removed.extend(gone.map(|id| (coll, id.clone())));
        }
        if !now.is_empty() {
            hashes.insert(coll, Arc::new(now));
        }
    }
    (hashes, removed)
}

/// The hashes of the archived agents of the last export, kept as they were.
fn carry_archived(old: &CollHashes, now: &mut CollHashes, archived: &AgentArchive) {
    for (id, hash) in old {
        if archived.contains(id) && !now.contains_key(id) {
            now.insert(id.clone(), *hash);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn doc(id: &str, n: u32) -> DocChange {
        DocChange::set(Coll::Items, id, json!({ "id": id, "n": n }))
    }

    fn first() -> Diff {
        diff(
            None,
            vec![doc("I-1", 1), doc("I-2", 1)],
            None,
            &AgentArchive::default(),
        )
    }

    #[test]
    fn the_first_export_sends_every_doc() {
        let d = first();
        assert_eq!(d.send.len(), 2);
        assert_eq!(d.removed.len(), 0);
        assert_eq!(total(&d.hashes), 2);
    }

    #[test]
    fn an_unchanged_doc_is_not_sent() {
        let before = first();
        let docs = vec![doc("I-1", 1), doc("I-2", 1)];
        let d = diff(Some(&before.hashes), docs, None, &AgentArchive::default());
        assert_eq!(d.send.len(), 0);
        assert_eq!(d.removed.len(), 0);
    }

    #[test]
    fn a_changed_doc_is_sent_alone() {
        let before = first();
        let docs = vec![doc("I-1", 1), doc("I-2", 2)];
        let d = diff(Some(&before.hashes), docs, None, &AgentArchive::default());
        assert_eq!(d.send.len(), 1);
        assert_eq!(d.send[0].id, "I-2");
    }

    #[test]
    fn a_new_doc_is_sent() {
        let before = first();
        let docs = vec![doc("I-1", 1), doc("I-2", 1), doc("I-3", 1)];
        let d = diff(Some(&before.hashes), docs, None, &AgentArchive::default());
        assert_eq!(d.send.len(), 1);
        assert_eq!(d.send[0].id, "I-3");
    }

    #[test]
    fn a_vanished_id_is_removed() {
        let before = first();
        let d = diff(
            Some(&before.hashes),
            vec![doc("I-1", 1)],
            None,
            &AgentArchive::default(),
        );
        assert_eq!(d.send.len(), 0);
        assert_eq!(d.removed, vec![(Coll::Items, "I-2".to_owned())]);
        assert_eq!(total(&d.hashes), 1);
    }

    #[test]
    fn a_removed_item_in_a_rebuilt_collection_is_a_delete() {
        let before = first();
        let docs = vec![doc("I-1", 1)];
        let d = diff(
            Some(&before.hashes),
            docs,
            Some(&[Coll::Items]),
            &AgentArchive::default(),
        );
        assert_eq!(d.removed, vec![(Coll::Items, "I-2".to_owned())]);
    }

    #[test]
    fn a_collection_outside_the_scope_keeps_its_hashes() {
        let before = first();
        let d = diff(
            Some(&before.hashes),
            Vec::new(),
            Some(&[Coll::Threads]),
            &AgentArchive::default(),
        );
        assert_eq!(d.send.len(), 0);
        assert_eq!(d.removed.len(), 0);
        assert_eq!(total(&d.hashes), 2);
    }

    #[test]
    fn an_archived_agent_keeps_its_hash_when_the_agents_are_built_from_the_held_board() {
        let old =
            json!({ "id": "A-1", "status": "done", "finishedAt": "2020-01-01T00:00:00.000Z" });
        let (_, archive) = argus_board::agent_archive::split(
            json!({ "agents": { "A-1": old } }),
            1_800_000_000_000,
        );
        let agent = |id: &str| DocChange::set(Coll::Agents, id, json!({ "id": id }));
        let none = AgentArchive::default();
        let before = diff(None, vec![agent("A-1"), agent("A-2")], None, &none);
        let docs = vec![agent("A-2")];
        let d = diff(Some(&before.hashes), docs, Some(&[Coll::Agents]), &archive);
        assert_eq!(d.send.len(), 0);
        assert_eq!(d.removed.len(), 0);
        assert_eq!(total(&d.hashes), 2);
        let lost = diff(
            Some(&before.hashes),
            vec![agent("A-2")],
            Some(&[Coll::Agents]),
            &none,
        );
        assert_eq!(lost.removed.len(), 1);
    }

    fn board(items: &str, threads: u32) -> Board {
        json!({ "items": { "I-1": { "title": items } }, "threads": { "lead": { "n": threads } } })
    }

    #[test]
    fn equal_boards_have_equal_sums_and_a_change_moves_one_section() {
        let (a, b) = (Arc::new(board("a", 1)), Arc::new(board("a", 1)));
        assert!(!Arc::ptr_eq(&a, &b));
        let (sa, sb) = (Sums::of(&a), Sums::of(&b));
        assert_eq!(sa, sb);
        let changed = Sums::of(&board("b", 1));
        assert_ne!(sa, changed);
        assert!(sa.moved(&changed, "items"));
        assert!(!sa.moved(&changed, "threads"));
        assert!(!sa.moved(&changed, "tests"));
    }

    #[test]
    fn a_missing_section_is_not_a_null_one() {
        let (without, with) = (Sums::of(&json!({})), Sums::of(&json!({ "items": null })));
        assert!(without.moved(&with, "items"));
        assert_ne!(without, with);
    }

    #[test]
    fn equal_values_hash_equal_and_order_in_arrays_counts() {
        let a = hash_doc(&json!({ "a": 1, "b": [1, 2] }));
        assert_eq!(a, hash_doc(&json!({ "a": 1, "b": [1, 2] })));
        assert_ne!(a, hash_doc(&json!({ "a": 1, "b": [2, 1] })));
    }
}
