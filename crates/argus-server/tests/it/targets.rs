//! The cargo target prune over HTTP, on throwaway project folders: an idle target is removed, a fresh one is kept, and
//! shadow mode prunes nothing. The prune rule itself is tested in `argus-targets`.
// test-tag: standard

use std::fs;
use std::path::Path;
use std::sync::Arc;

use argus_server::TargetOptions;
use argus_testkit::{TestOptions, TestServer};
use filetime::{FileTime, set_file_mtime};
use serde_json::json;

const WATCHED: [&str; 5] = [
    "",
    "debug",
    "debug/deps",
    "debug/.fingerprint",
    "debug/incremental",
];

fn cargo_project(dir: &Path, name: &str, idle: bool) -> String {
    let root = dir.join(name);
    for folder in ["deps", ".fingerprint", "incremental"] {
        fs::create_dir_all(root.join("target/debug").join(folder)).expect("folder");
    }
    fs::write(root.join("Cargo.toml"), "[workspace]").expect("manifest");
    fs::write(root.join("target/CACHEDIR.TAG"), "sig").expect("tag");
    fs::write(root.join("target/debug/deps/a.rlib"), vec![0u8; 64]).expect("file");
    if idle {
        let ten_days_ago =
            FileTime::from_unix_time(FileTime::now().unix_seconds() - 10 * 86_400, 0);
        for watched in WATCHED {
            set_file_mtime(root.join("target").join(watched), ten_days_ago).expect("mtime");
        }
    }
    root.display().to_string()
}

struct Targets {
    t: TestServer,
    idle: String,
    fresh: String,
    _dirs: tempfile::TempDir,
}

async fn targets(shadow: bool) -> Targets {
    let dirs = tempfile::tempdir().expect("temp dir");
    let idle = cargo_project(dirs.path(), "idle", true);
    let fresh = cargo_project(dirs.path(), "fresh", false);
    let t = TestServer::start(TestOptions {
        shadow,
        config: json!({ "projectRoots": { "idle": idle, "fresh": fresh } }),
        tweak: Some(Arc::new(|opts| {
            opts.worktrees.enabled = false;
            opts.targets = TargetOptions {
                enabled: true,
                timers: false,
            };
        })),
        ..TestOptions::default()
    })
    .await;
    Targets {
        t,
        idle,
        fresh,
        _dirs: dirs,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_listing_says_what_the_next_prune_does() {
    let c = targets(false).await;
    let body = c.t.get("/api/targets").await.json();
    assert_eq!(body["shadow"], false);
    assert_eq!(body["lastPrune"], json!(null));
    let rows = body["targets"].as_array().expect("rows");
    let next = |label: &str| {
        rows.iter()
            .find(|r| r["label"] == label)
            .map(|r| r["next"].clone())
    };
    assert_eq!(next("idle"), Some(json!("removeWhole")));
    assert_eq!(next("fresh"), Some(json!("busy")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prune_removes_the_idle_target_and_keeps_the_fresh_one() {
    let c = targets(false).await;
    let done = c.t.write("POST", "/api/targets/prune", &json!({})).await;
    assert_eq!(done.status, 200, "{}", done.text());
    assert_eq!(done.json()["freedBytes"], 67);
    assert!(!Path::new(&c.idle).join("target").exists());
    assert!(
        Path::new(&c.fresh)
            .join("target/debug/deps/a.rlib")
            .exists()
    );
    let lines = c.t.get("/api/activity?kind=cargo-targets").await.json();
    assert_eq!(lines["activity"].as_array().map(Vec::len), Some(1));
    let body = c.t.get("/api/targets").await.json();
    assert_eq!(body["lastPrune"]["freedBytes"], 67);
}

#[tokio::test(flavor = "multi_thread")]
async fn shadow_mode_prunes_nothing() {
    let c = targets(true).await;
    let done = c.t.write("POST", "/api/targets/prune", &json!({})).await;
    assert_eq!(done.status, 403, "{}", done.text());
    assert!(Path::new(&c.idle).join("target").exists());
}
