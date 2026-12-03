//! The truth service: commits go to the rows and out to `board.json`, an outside write is
//! taken in, a crash between commit and flush is recovered, a merge is backed up and told, and
//! stop leaves the file true and the locks free.
//! Keep rule: S3.
// test-tag: standard

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use argus_board::error::BoardError;
use argus_board::store::truth::BoardTruth;
use argus_board::store::{
    LockWait, read_board, read_board_file, save_board, try_lock, with_board, with_board_async,
};
use argus_core::log::{LOG_MAX_BYTES, Logger};
use argus_core::redact::Redactor;
use argus_core::{Bus, Paths};
use argus_store::Db;
use argus_sync::{ScopeQueue, SyncOptions, SyncService, Truth, TruthEvents};
use argus_testkit::make_home;
use serde_json::{Value, json};
use tempfile::TempDir;

struct Told(Mutex<Vec<(String, PathBuf)>>);

impl TruthEvents for Told {
    fn conflict(&self, key: &str, backup: &Path) {
        self.0
            .lock()
            .unwrap()
            .push((key.to_owned(), backup.to_path_buf()));
    }
}

struct Harness {
    home: TempDir,
    _dashboard: TempDir,
    db: Arc<Db>,
    sync: SyncService,
    told: Arc<Told>,
}

impl Harness {
    fn new() -> Harness {
        let home = tempfile::tempdir().expect("coord home");
        let dashboard = tempfile::tempdir().expect("dashboard home");
        make_home(home.path());
        let paths = Paths::new(home.path(), Some(dashboard.path().to_path_buf()));
        let db =
            Arc::new(Db::open(&dashboard.path().join("dashboard.db"), Bus::new()).expect("db"));
        let config = argus_core::config::load_config(&paths, None).expect("config");
        let log = Logger::new(
            dashboard.path().join("server.log"),
            Redactor::default(),
            LOG_MAX_BYTES,
        );
        let sync = SyncService::new(SyncOptions {
            paths,
            db: Arc::clone(&db),
            config: Arc::new(RwLock::new(config)),
            log: Arc::new(log),
            runs: None,
            queue: ScopeQueue::new(),
        });
        Harness {
            home,
            _dashboard: dashboard,
            db,
            sync,
            told: Arc::new(Told(Mutex::new(Vec::new()))),
        }
    }

    fn start(&self) -> Arc<Truth> {
        self.sync
            .start_truth(Arc::clone(&self.told) as Arc<dyn TruthEvents>)
    }

    fn home(&self) -> &Path {
        self.home.path()
    }

    fn file(&self, key: &str) -> Value {
        read_board_file(self.home(), key)
            .expect("read")
            .expect("board file")
    }

    fn lock_file(&self, key: &str) -> PathBuf {
        self.home().join(key).join("board.lock")
    }

    /// Rows say `owed` is the truth while the file still holds `exported`.
    fn crash_with(&self, key: &str, exported: &Value, owed: &Value) {
        let file = self.home().join(key).join("board.json");
        let meta = std::fs::metadata(file).expect("stat");
        let mtime = meta
            .modified()
            .expect("mtime")
            .duration_since(std::time::UNIX_EPOCH)
            .expect("epoch")
            .as_millis();
        self.db
            .tx(|tx| {
                argus_store::commit(tx.conn(), key, None, exported)?;
                argus_store::mark_exported(
                    tx.conn(),
                    key,
                    i64::try_from(meta.len()).expect("len"),
                    i64::try_from(mtime).expect("ms"),
                    "x",
                )?;
                argus_store::commit(tx.conn(), key, Some(exported), owed)?;
                Ok(())
            })
            .expect("rows");
    }
}

fn wait_flushed(truth: &Truth, key: &str) {
    let seq = truth.seq(key).expect("seq");
    let until = Instant::now() + Duration::from_secs(10);
    while !truth.flushed(key, seq) {
        assert!(Instant::now() < until, "flush never came");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn bump(board: &mut Value, name: &str) {
    let n = board["counters"][name].as_i64().unwrap_or(0);
    board["counters"][name] = json!(n + 1);
}

#[test]
fn a_crash_between_commit_and_flush_is_recovered_on_start() {
    let h = Harness::new();
    let before = h.file("beta");
    let mut owed = before.clone();
    owed["items"]["I-1"]["title"] = json!("Written only to the rows");
    h.crash_with("beta", &before, &owed);
    let truth = h.start();
    wait_flushed(&truth, "beta");
    assert_eq!(
        h.file("beta")["items"]["I-1"]["title"],
        json!("Written only to the rows")
    );
    h.sync.stop_truth();
    assert!(!h.lock_file("beta").exists());
}

#[test]
fn an_outside_write_between_two_commits_keeps_both() {
    let h = Harness::new();
    let truth = h.start();
    with_board(h.home(), "beta", false, |b| {
        b["items"]["I-1"]["title"] = json!("first");
        Ok(())
    })
    .expect("first");
    wait_flushed(&truth, "beta");
    let mut outside = h.file("beta");
    outside["entries"]["Q-1"]["text"] = json!("written by somebody else, longer");
    save_board(h.home(), &outside).expect("outside save");
    with_board(h.home(), "beta", false, |b| {
        b["items"]["I-1"]["description"] = json!("second");
        Ok(())
    })
    .expect("second");
    wait_flushed(&truth, "beta");
    let file = h.file("beta");
    assert_eq!(file["items"]["I-1"]["title"], json!("first"));
    assert_eq!(file["items"]["I-1"]["description"], json!("second"));
    assert_eq!(
        file["entries"]["Q-1"]["text"],
        json!("written by somebody else, longer")
    );
    h.sync.stop_truth();
}

#[test]
fn two_hundred_interleaved_commits_are_all_counted() {
    let h = Harness::new();
    let truth = h.start();
    let home = h.home().to_path_buf();
    let mut workers = Vec::new();
    for _ in 0..2 {
        let served = home.clone();
        workers.push(std::thread::spawn(move || {
            for _ in 0..50 {
                with_board(&served, "beta", false, |b| {
                    bump(b, "N");
                    Ok(())
                })
                .expect("truth commit");
            }
        }));
        let filed = home.clone();
        workers.push(std::thread::spawn(move || file_commits(&filed, 50)));
    }
    for w in workers {
        w.join().expect("worker");
    }
    with_board(&home, "beta", false, |_| Ok(())).expect("take in the last file write");
    wait_flushed(&truth, "beta");
    let board = read_board(&home, "beta").expect("read").expect("board");
    assert_eq!(board["counters"]["N"], json!(100));
    assert_eq!(board["counters"]["F"], json!(100));
    assert_eq!(h.file("beta")["counters"]["N"], json!(100));
    h.sync.stop_truth();
}

fn file_commits(home: &Path, count: usize) {
    let dir = home.join("beta");
    for _ in 0..count {
        let lock = loop {
            if let Some(lock) = try_lock(&dir).expect("lock") {
                break lock;
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        let mut board = read_board_file(home, "beta").expect("read").expect("board");
        bump(&mut board, "F");
        save_board(home, &board).expect("save");
        drop(lock);
    }
}

#[test]
fn a_file_changed_behind_owed_commits_is_merged_backed_up_and_told() {
    let h = Harness::new();
    let before = h.file("beta");
    let mut owed = before.clone();
    owed["entries"]["Q-1"]["text"] = json!("rows side");
    h.crash_with("beta", &before, &owed);
    let mut outside = before.clone();
    outside["items"]["I-1"]["title"] = json!("file side, and a much longer title than before");
    save_board(h.home(), &outside).expect("outside save");
    drop(h.start());
    h.sync.stop_truth();
    assert_eq!(h.told.0.lock().unwrap().len(), 1);
    let file = h.file("beta");
    assert_eq!(file["entries"]["Q-1"]["text"], json!("rows side"));
    assert_eq!(
        file["items"]["I-1"]["title"],
        json!("file side, and a much longer title than before")
    );
    let backups = std::fs::read_dir(h.home().join("beta"))
        .expect("dir")
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("board.conflict.")
        })
        .count();
    assert_eq!(backups, 1);
}

#[test]
fn a_doc_the_truth_deleted_stays_deleted_when_the_file_changes_another() {
    let h = Harness::new();
    let before = h.file("beta");
    assert!(before["entries"]["Q-1"].is_object());
    let mut owed = before.clone();
    owed["entries"]
        .as_object_mut()
        .expect("entries")
        .remove("Q-1");
    h.crash_with("beta", &before, &owed);
    let mut outside = before.clone();
    outside["items"]["I-1"]["title"] = json!("file side, and a much longer title than before");
    save_board(h.home(), &outside).expect("outside save");
    drop(h.start());
    h.sync.stop_truth();
    let file = h.file("beta");
    assert_eq!(file["entries"]["Q-1"], Value::Null);
    assert_eq!(
        file["items"]["I-1"]["title"],
        json!("file side, and a much longer title than before")
    );
}

#[test]
fn stop_flushes_every_board_and_frees_the_locks() {
    let h = Harness::new();
    let _truth = h.start();
    with_board(h.home(), "beta", false, |b| {
        b["items"]["I-1"]["title"] = json!("kept by stop");
        Ok(())
    })
    .expect("commit");
    h.sync.stop_truth();
    assert_eq!(
        h.file("beta")["items"]["I-1"]["title"],
        json!("kept by stop")
    );
    assert!(!h.lock_file("beta").exists());
    assert!(!h.lock_file("alpha").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn with_board_async_returns_only_after_the_file_is_written() {
    let h = Harness::new();
    let _truth = h.start();
    with_board_async(h.home(), "beta", LockWait::default(), |b| {
        b["items"]["I-1"]["title"] = json!("on disk when I return");
        Ok(())
    })
    .await
    .expect("commit");
    assert_eq!(
        h.file("beta")["items"]["I-1"]["title"],
        json!("on disk when I return")
    );
    h.sync.stop_truth();
}

#[test]
fn a_commit_reads_its_own_board_and_a_nested_commit_on_it_is_locked_at_once() {
    let h = Harness::new();
    let truth = h.start();
    let home = h.home().to_path_buf();
    let started = Instant::now();
    with_board(&home, "beta", false, |b| {
        let own = read_board(&home, "beta")?.expect("its own board");
        assert_eq!(own["project"], b["project"]);
        let nested = with_board(&home, "beta", false, |_| Ok(()));
        assert!(matches!(nested, Err(BoardError::Locked(_))));
        b["items"]["I-1"]["title"] = json!("after the nested call");
        Ok(())
    })
    .expect("outer commit");
    assert!(started.elapsed() < Duration::from_secs(5));
    wait_flushed(&truth, "beta");
    assert_eq!(
        h.file("beta")["items"]["I-1"]["title"],
        json!("after the nested call")
    );
    h.sync.stop_truth();
}

#[test]
fn a_folder_deleted_under_a_running_truth_stays_deleted() {
    let h = Harness::new();
    let truth = h.start();
    with_board(h.home(), "beta", false, |b| {
        b["items"]["I-1"]["title"] = json!("before the delete");
        Ok(())
    })
    .expect("commit");
    wait_flushed(&truth, "beta");
    std::fs::remove_dir_all(h.home().join("beta")).expect("delete the folder");
    let heartbeat = with_board(h.home(), "beta", false, |b| {
        bump(b, "N");
        Ok(())
    });
    assert!(matches!(heartbeat, Err(BoardError::Missing(_))));
    assert!(!h.home().join("beta").exists());
    assert_eq!(read_board(h.home(), "beta").expect("read"), None);
    h.sync.stop_truth();
    assert!(!h.home().join("beta").exists());
}
