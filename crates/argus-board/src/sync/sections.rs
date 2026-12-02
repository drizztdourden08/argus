//! Which top-level board sections each exported collection reads, so an export can rebuild
//! only the collections whose inputs changed. The map is read off `export.rs` and what it calls
//! (`blocked`, `served`, `launchers`, `agent_docs`): a collection lists every section any of
//! its docs reads. One that reads the clock or the home (not only the board) lists none and
//! always rebuilds.

use argus_core::Coll;

/// Every collection `export_docs_at` builds, in the order it builds them.
pub const BUILT_COLLECTIONS: [Coll; 16] = [
    Coll::Threads,
    Coll::Items,
    Coll::Tests,
    Coll::Entries,
    Coll::Locks,
    Coll::Actions,
    Coll::Agents,
    Coll::Log,
    Coll::Builds,
    Coll::Launchers,
    Coll::Prs,
    Coll::Cards,
    Coll::Deps,
    Coll::Boards,
    Coll::Meta,
    Coll::Launches,
];

/// The sections the docs of a collection read, or `None` when the docs also read something that
/// is not a board section: the clock (the launcher usage window), the home's identity table and
/// the board's own scalars (`meta`).
#[must_use]
fn inputs(coll: Coll) -> Option<&'static [&'static str]> {
    match coll {
        // `blocked` follows blockedBy into items, tests, actions and entries; `working_on` reads
        // agents; `served_by` reads launchers and worktreeLinks.
        Coll::Items => Some(&[
            "items",
            "tests",
            "actions",
            "entries",
            "agents",
            "launchers",
            "worktreeLinks",
        ]),
        Coll::Threads => Some(&["threads"]),
        Coll::Tests => Some(&["tests"]),
        Coll::Entries => Some(&["entries"]),
        Coll::Locks => Some(&["locks"]),
        Coll::Actions => Some(&["actions"]),
        Coll::Agents => Some(&["agents"]),
        Coll::Log => Some(&["log"]),
        Coll::Builds => Some(&["builds"]),
        Coll::Prs => Some(&["prs"]),
        Coll::Cards => Some(&["cards"]),
        Coll::Deps => Some(&["deps"]),
        Coll::Boards => Some(&["boards", "cards"]),
        Coll::Launches => Some(&["runDefs"]),
        _ => None,
    }
}

/// Every top-level section some collection reads: the sections an export keeps a hash of.
pub const INPUT_SECTIONS: [&str; 16] = [
    "items",
    "tests",
    "actions",
    "entries",
    "agents",
    "launchers",
    "worktreeLinks",
    "threads",
    "locks",
    "log",
    "builds",
    "prs",
    "cards",
    "deps",
    "boards",
    "runDefs",
];

/// The collections to rebuild after the board changed: those that have no pinned inputs and
/// those one of whose input sections `moved` says is not the same as in the board before. A
/// missing section and a null one are different values; telling them apart only rebuilds more.
#[must_use]
pub fn stale_colls(moved: impl Fn(&str) -> bool) -> Vec<Coll> {
    BUILT_COLLECTIONS
        .iter()
        .copied()
        .filter(|coll| match inputs(*coll) {
            None => true,
            Some(names) => names.iter().any(|n| moved(n)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::Board;

    fn stale_between(old: &Board, new: &Board) -> Vec<Coll> {
        stale_colls(|n| old.get(n) != new.get(n))
    }

    #[test]
    fn a_change_in_items_rebuilds_items_and_not_threads() {
        let old = json!({ "items": { "I-1": { "title": "a" } }, "threads": { "lead": {} } });
        let new = json!({ "items": { "I-1": { "title": "b" } }, "threads": { "lead": {} } });
        let stale = stale_between(&old, &new);
        assert!(stale.contains(&Coll::Items));
        assert!(!stale.contains(&Coll::Threads));
        assert!(!stale.contains(&Coll::Tests));
    }

    #[test]
    fn a_change_in_a_linked_section_rebuilds_the_items_too() {
        let old = json!({ "tests": { "T-1": { "status": "fail" } } });
        let new = json!({ "tests": { "T-1": { "status": "pass" } } });
        let stale = stale_between(&old, &new);
        assert!(stale.contains(&Coll::Items));
        assert!(stale.contains(&Coll::Tests));
    }

    #[test]
    fn meta_and_launchers_always_rebuild() {
        let board = json!({ "items": {} });
        let stale = stale_between(&board, &board);
        assert_eq!(stale, vec![Coll::Launchers, Coll::Meta]);
    }

    #[test]
    fn every_section_a_collection_reads_is_listed_as_an_input() {
        for coll in BUILT_COLLECTIONS {
            for name in inputs(coll).unwrap_or_default() {
                assert!(INPUT_SECTIONS.contains(name), "{name} is not listed");
            }
        }
    }
}
