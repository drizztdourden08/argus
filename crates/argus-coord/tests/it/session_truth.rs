//! The session scan reads boards through an installed truth, in the truth's key order, and
//! touches no board file.

// test-tag: critical

use std::sync::Arc;

use argus_board::Board;
use argus_board::error::BoardError;
use argus_board::store::truth::{self, BoardTruth, Mutation};
use argus_coord::who::project_of_session;
use serde_json::json;

struct Fixed(Vec<(&'static str, Arc<Board>)>);

impl BoardTruth for Fixed {
    fn read(&self, key: &str) -> Result<Option<Arc<Board>>, BoardError> {
        Ok(self.0.iter().find(|b| b.0 == key).map(|b| b.1.clone()))
    }

    fn mutate(&self, key: &str, _create: bool, _f: Mutation<'_>) -> Result<(), BoardError> {
        Err(BoardError::Missing(key.to_owned()))
    }

    fn seq(&self, _key: &str) -> Option<u64> {
        Some(1)
    }

    fn keys(&self) -> Vec<String> {
        self.0.iter().map(|b| b.0.to_owned()).collect()
    }
}

fn board(status: &str) -> Arc<Board> {
    Arc::new(json!({"threads": {"t": {"sessionId": "sid", "status": status}}}))
}

#[test]
fn the_scan_follows_the_truth_key_order_and_skips_ended_threads() {
    let home = tempfile::tempdir().expect("temp dir");
    let fixed = Fixed(vec![
        ("zzz", board("done")),
        ("mmm", board("active")),
        ("aaa", board("active")),
    ]);
    truth::install(home.path(), Arc::new(fixed));
    let found = project_of_session(home.path(), "sid");
    assert_eq!(found.as_deref(), Some("mmm"));
    assert_eq!(project_of_session(home.path(), "other"), None);
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
    truth::uninstall(home.path());
}
