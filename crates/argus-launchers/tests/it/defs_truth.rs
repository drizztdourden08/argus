//! `BoardFileDefs` reads through `read_board`, so an installed truth is its source.

use std::sync::Arc;

use argus_board::Board;
use argus_board::error::BoardError;
use argus_board::store::truth::{self, BoardTruth, Mutation};
use argus_launchers::{BoardFileDefs, DefsSource};
use serde_json::json;

struct One(Arc<Board>);

impl BoardTruth for One {
    fn read(&self, key: &str) -> Result<Option<Arc<Board>>, BoardError> {
        Ok((key == "alpha").then(|| self.0.clone()))
    }

    fn mutate(&self, key: &str, _create: bool, _f: Mutation<'_>) -> Result<(), BoardError> {
        Err(BoardError::Missing(key.to_owned()))
    }

    fn seq(&self, _key: &str) -> Option<u64> {
        Some(1)
    }

    fn keys(&self) -> Vec<String> {
        vec!["alpha".to_owned()]
    }
}

#[test]
fn defs_come_from_the_truth_and_no_file_is_needed() {
    let home = tempfile::tempdir().expect("temp dir");
    let def = json!({"cmd": "pnpm dev"});
    let board = Arc::new(json!({"runDefs": {"dev": def}}));
    truth::install(home.path(), Arc::new(One(board)));
    let source = BoardFileDefs::new(home.path(), None);
    assert_eq!(source.defs("alpha").len(), 1);
    assert_eq!(source.defs("nobody").len(), 0);
    truth::uninstall(home.path());
}
