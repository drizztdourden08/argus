//! The install seam: a truth installed for one home takes every board call of that home, and
//! only that home; a server-marked board lock is never stale while its pid lives.

// test-tag: critical

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use argus_board::BoardError;
use argus_board::store::truth::{self, BoardTruth, Mutation};
use argus_board::store::{
    board_dir, board_path, read_board, read_board_shared, try_lock, with_board, with_board_async,
};
use argus_board::{Board, store::LockWait};
use serde_json::json;
use tempfile::TempDir;

#[derive(Default)]
struct Fake {
    boards: Mutex<Vec<(String, Arc<Board>, u64)>>,
}

impl BoardTruth for Fake {
    fn read(&self, key: &str) -> Result<Option<Arc<Board>>, BoardError> {
        let boards = self.boards.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(boards.iter().find(|b| b.0 == key).map(|b| b.1.clone()))
    }

    fn mutate(&self, key: &str, create: bool, f: Mutation<'_>) -> Result<(), BoardError> {
        let mut boards = self.boards.lock().unwrap_or_else(PoisonError::into_inner);
        let at = boards.iter().position(|b| b.0 == key);
        let mut board = match at {
            Some(i) => Board::clone(&boards[i].1),
            None if create => json!({"project": key}),
            None => return Err(BoardError::Missing(key.to_owned())),
        };
        f(&mut board)?;
        match at {
            Some(i) => {
                boards[i].1 = Arc::new(board);
                boards[i].2 += 1;
            }
            None => boards.push((key.to_owned(), Arc::new(board), 1)),
        }
        Ok(())
    }

    fn seq(&self, key: &str) -> Option<u64> {
        let boards = self.boards.lock().unwrap_or_else(PoisonError::into_inner);
        boards.iter().find(|b| b.0 == key).map(|b| b.2)
    }

    fn keys(&self) -> Vec<String> {
        let boards = self.boards.lock().unwrap_or_else(PoisonError::into_inner);
        boards.iter().map(|b| b.0.clone()).collect()
    }
}

fn installed() -> (TempDir, Arc<Fake>) {
    let home = tempfile::tempdir().expect("temp dir");
    let fake = Arc::new(Fake::default());
    truth::install(home.path(), fake.clone());
    (home, fake)
}

#[test]
fn two_homes_are_isolated_one_on_a_truth_the_other_on_files() {
    let (served, fake) = installed();
    let plain = tempfile::tempdir().expect("temp dir");
    with_board(served.path(), "p", true, |b| {
        b["name"] = json!("served");
        Ok(())
    })
    .expect("served write");
    with_board(plain.path(), "p", true, |b| {
        b["name"] = json!("filed");
        Ok(())
    })
    .expect("file write");
    let served_name = read_board(served.path(), "p").unwrap().unwrap()["name"].clone();
    let plain_name = read_board(plain.path(), "p").unwrap().unwrap()["name"].clone();
    assert_eq!(served_name, json!("served"));
    assert_eq!(plain_name, json!("filed"));
    assert_eq!(fake.seq("p"), Some(1));
    assert!(board_path(plain.path(), "p").exists());
    truth::uninstall(served.path());
    assert!(read_board(served.path(), "p").unwrap().is_none());
}

#[tokio::test]
async fn with_a_truth_installed_no_board_file_or_lock_is_touched() {
    let (home, fake) = installed();
    with_board_async(
        home.path(),
        "p",
        LockWait {
            create: true,
            ..LockWait::default()
        },
        |b| {
            b["n"] = json!(1);
            Ok(())
        },
    )
    .await
    .expect("async write");
    with_board(home.path(), "p", false, |b| {
        b["n"] = json!(2);
        Ok(())
    })
    .expect("write");
    let shared = read_board_shared(home.path(), "p").unwrap().unwrap();
    assert_eq!(shared["n"], json!(2));
    assert_eq!(fake.seq("p"), Some(2));
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
    truth::uninstall(home.path());
}

#[test]
fn a_missing_board_without_create_is_refused_through_the_truth() {
    let (home, _fake) = installed();
    let err = with_board(home.path(), "nope", false, |_| Ok(())).unwrap_err();
    assert!(matches!(err, BoardError::Missing(_)));
    truth::uninstall(home.path());
}

fn lock_with(home: &Path, text: &str) -> std::path::PathBuf {
    let dir = board_dir(home, "p");
    fs::create_dir_all(&dir).expect("dir");
    let file = dir.join("board.lock");
    fs::write(&file, text).expect("lock");
    file
}

#[test]
fn a_server_marked_lock_with_a_live_pid_is_never_stale() {
    let home = tempfile::tempdir().expect("temp dir");
    let file = lock_with(
        home.path(),
        &format!("argus-server {} boot", std::process::id()),
    );
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
    fs::File::options()
        .write(true)
        .open(&file)
        .and_then(|f| f.set_modified(old))
        .expect("age the lock");
    let got = try_lock(&board_dir(home.path(), "p")).expect("no error");
    assert!(got.is_none());
    assert!(file.exists());
}

#[test]
fn a_server_marked_lock_with_a_dead_pid_is_refused_not_broken() {
    let home = tempfile::tempdir().expect("temp dir");
    let file = lock_with(home.path(), "argus-server 4294967 boot");
    let err = try_lock(&board_dir(home.path(), "p")).unwrap_err();
    assert!(
        err.to_string()
            .contains("unsaved server changes; argus start")
    );
    assert!(file.exists());
}
