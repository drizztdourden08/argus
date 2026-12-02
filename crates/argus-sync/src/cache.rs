//! What the last export of a key left in the store: one 64-bit hash per built doc and the board
//! it came from. The next export sends the store only the docs whose hash moved and a delete
//! for each id the board no longer builds. The store keeps its own hash gate behind this one.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use argus_board::Board;
use argus_core::{Coll, DocChange, DocOp};
use serde_json::Value;

/// A doc by collection and id.
pub(crate) type DocKey = (Coll, String);

/// A hash per built doc.
pub(crate) type Hashes = HashMap<DocKey, u64>;

/// Every this many incremental exports a debug build checks the result against a full replace.
pub(crate) const AUDIT_EVERY: u32 = 50;

/// The last export of one key.
pub(crate) struct KeyCache {
    pub hashes: Hashes,
    pub board: Arc<Board>,
    pub incremental: u32,
}

/// What an export has to send the store.
pub(crate) struct Diff {
    /// The docs that are new or changed, plus any non-set change as it came.
    pub send: Vec<DocChange>,
    /// The ids the last export had and this one does not.
    pub removed: Vec<DocKey>,
    /// The hash of every doc built now.
    pub hashes: Hashes,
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
/// of a key since start) every doc is sent and nothing is removed.
pub(crate) fn diff(prev: Option<&Hashes>, docs: Vec<DocChange>) -> Diff {
    let mut hashes = Hashes::with_capacity(docs.len());
    let mut send = Vec::new();
    for doc in docs {
        let Some(data) = doc.data.as_ref().filter(|_| doc.op == DocOp::Set) else {
            send.push(doc);
            continue;
        };
        let key = (doc.coll, doc.id.clone());
        let hash = hash_doc(data);
        let same = prev.is_some_and(|p| p.get(&key) == Some(&hash));
        hashes.insert(key, hash);
        if !same {
            send.push(doc);
        }
    }
    let removed = prev
        .into_iter()
        .flat_map(|p| p.keys())
        .filter(|k| !hashes.contains_key(*k))
        .cloned()
        .collect();
    Diff {
        send,
        removed,
        hashes,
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
        diff(None, vec![doc("I-1", 1), doc("I-2", 1)])
    }

    #[test]
    fn the_first_export_sends_every_doc() {
        let d = first();
        assert_eq!(d.send.len(), 2);
        assert_eq!(d.removed.len(), 0);
        assert_eq!(d.hashes.len(), 2);
    }

    #[test]
    fn an_unchanged_doc_is_not_sent() {
        let before = first();
        let d = diff(Some(&before.hashes), vec![doc("I-1", 1), doc("I-2", 1)]);
        assert_eq!(d.send.len(), 0);
        assert_eq!(d.removed.len(), 0);
    }

    #[test]
    fn a_changed_doc_is_sent_alone() {
        let before = first();
        let d = diff(Some(&before.hashes), vec![doc("I-1", 1), doc("I-2", 2)]);
        assert_eq!(d.send.len(), 1);
        assert_eq!(d.send[0].id, "I-2");
    }

    #[test]
    fn a_new_doc_is_sent() {
        let before = first();
        let docs = vec![doc("I-1", 1), doc("I-2", 1), doc("I-3", 1)];
        let d = diff(Some(&before.hashes), docs);
        assert_eq!(d.send.len(), 1);
        assert_eq!(d.send[0].id, "I-3");
    }

    #[test]
    fn a_vanished_id_is_removed() {
        let before = first();
        let d = diff(Some(&before.hashes), vec![doc("I-1", 1)]);
        assert_eq!(d.send.len(), 0);
        assert_eq!(d.removed, vec![(Coll::Items, "I-2".to_owned())]);
        assert_eq!(d.hashes.len(), 1);
    }

    #[test]
    fn equal_values_hash_equal_and_order_in_arrays_counts() {
        let a = hash_doc(&json!({ "a": 1, "b": [1, 2] }));
        assert_eq!(a, hash_doc(&json!({ "a": 1, "b": [1, 2] })));
        assert_ne!(a, hash_doc(&json!({ "a": 1, "b": [2, 1] })));
    }
}
