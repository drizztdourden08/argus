//! Which collections an export has to build. With no export before, all of them. After one, the
//! collections whose input sections of the board moved, plus the ones an overlay touches when
//! its owner said its input changed since that export.

use argus_board::Board;
use argus_board::sync::stale_colls;
use argus_core::Coll;

use crate::cache::KeyCache;

/// The collections to build for `board`, `None` for all of them (the first export of a key).
/// `generation` is the overlay generation now and `overlay` the collections the overlays touch.
pub(crate) fn plan(
    prev: Option<&KeyCache>,
    board: &Board,
    generation: u64,
    overlay: &[Coll],
) -> Option<Vec<Coll>> {
    let p = prev?;
    let mut colls = stale_colls(&p.board, board);
    if p.generation != generation {
        for coll in overlay {
            if !colls.contains(coll) {
                colls.push(*coll);
            }
        }
    }
    Some(colls)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Instant;

    use serde_json::json;

    use super::*;

    fn cache_of(board: &Board, generation: u64) -> KeyCache {
        KeyCache {
            hashes: crate::cache::Hashes::new(),
            board: Arc::new(board.clone()),
            incremental: 0,
            generation,
            built: Instant::now(),
            stamp: None,
        }
    }

    #[test]
    fn no_export_before_builds_everything() {
        let board = json!({});
        assert_eq!(plan(None, &board, 0, &[]), None);
    }

    #[test]
    fn a_change_in_items_rebuilds_items_and_not_threads() {
        let old = json!({ "items": { "I-1": { "title": "a" } }, "threads": { "lead": {} } });
        let new = json!({ "items": { "I-1": { "title": "b" } }, "threads": { "lead": {} } });
        let colls = plan(Some(&cache_of(&old, 0)), &new, 0, &[]).unwrap();
        assert!(colls.contains(&Coll::Items));
        assert!(!colls.contains(&Coll::Threads));
    }

    #[test]
    fn a_bumped_overlay_generation_rebuilds_the_overlay_collection_of_an_unchanged_board() {
        let board = json!({ "agents": { "A-1": {} }, "threads": { "lead": {} } });
        let cache = cache_of(&board, 1);
        let same = plan(Some(&cache), &board, 1, &[Coll::Agents]).unwrap();
        assert!(!same.contains(&Coll::Agents));
        let bumped = plan(Some(&cache), &board, 2, &[Coll::Agents]).unwrap();
        assert!(bumped.contains(&Coll::Agents));
        assert!(!bumped.contains(&Coll::Threads));
    }
}
