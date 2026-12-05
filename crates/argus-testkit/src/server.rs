//! A real server on an ephemeral loopback port with throwaway homes. Requests go through the
//! small client, so a test can set any header; the bearer is sent only when the test asks.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use argus_board::store::truth::lookup;
use argus_core::Paths;
use argus_core::clock::{ManualClock, now_ms};
use argus_server::{ServeMode, ServeOptions, ServerHandle, Services, serve};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{Reply, Request, SseReader, make_home, request};

/// Changes the serve options of a test server after the testkit set them.
pub type Tweak = Arc<dyn Fn(&mut ServeOptions) + Send + Sync>;

/// How to start a test server. Services that sample or act on the machine are off unless a
/// tweak turns them on.
pub struct TestOptions {
    /// Write the fixture boards first.
    pub seed: bool,
    /// Keys merged into `config.json` before the start (one level deep).
    pub config: Value,
    /// Run the sync service.
    pub sync: bool,
    /// Shadow mode.
    pub shadow: bool,
    /// The SSE heartbeat.
    pub heartbeat: Duration,
    /// Reuse a coord home (a restart).
    pub coord_home: Option<PathBuf>,
    /// Reuse a dashboard home (a restart).
    pub dashboard_home: Option<PathBuf>,
    /// Last say on the serve options (a service's seams).
    pub tweak: Option<Tweak>,
    /// Who drives the wake engine.
    pub wakes: Wakes,
}

/// Who drives the wake engine of a test server.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Wakes {
    /// The server's own timer and clock.
    #[default]
    Live,
    /// The test: the periodic timer is off and the clock is manual, so the engine moves only
    /// through [`TestServer::tick_wakes`] and [`TestServer::advance_wakes`].
    Manual,
}

impl Default for TestOptions {
    fn default() -> Self {
        TestOptions {
            seed: false,
            config: json!({}),
            sync: true,
            shadow: false,
            heartbeat: Duration::from_secs(15),
            coord_home: None,
            dashboard_home: None,
            tweak: None,
            wakes: Wakes::Live,
        }
    }
}

/// A running test server.
pub struct TestServer {
    /// `http://127.0.0.1:<port>`.
    pub url: String,
    /// The port.
    pub port: u16,
    /// The token.
    pub token: String,
    /// The coord home.
    pub coord_home: PathBuf,
    /// The dashboard home.
    pub dashboard_home: PathBuf,
    /// The services.
    pub svc: Arc<Services>,
    wake_clock: Option<ManualClock>,
    handle: Option<ServerHandle>,
    dirs: Vec<TempDir>,
}

fn patch_config(paths: &Paths, patch: &Value) {
    let Some(patch) = patch.as_object().filter(|p| !p.is_empty()) else {
        return;
    };
    let mut c = argus_core::config::load_config(paths, None).expect("config");
    let mut v = serde_json::to_value(&c).expect("config json");
    for (k, val) in patch {
        match (v.get_mut(k), val) {
            (Some(Value::Object(have)), Value::Object(add)) => have.extend(add.clone()),
            _ => v[k] = val.clone(),
        }
    }
    c = serde_json::from_value(v).expect("patched config");
    argus_core::config::save_config(paths, &c, None).expect("save config");
}

fn dir_or_temp(given: Option<PathBuf>, dirs: &mut Vec<TempDir>) -> PathBuf {
    given.unwrap_or_else(|| {
        let d = tempfile::tempdir().expect("temp dir");
        let p = d.path().to_path_buf();
        dirs.push(d);
        p
    })
}

impl TestServer {
    /// Starts a server.
    ///
    /// # Panics
    /// When it does not start (a test failure).
    pub async fn start(o: TestOptions) -> TestServer {
        let mut dirs = Vec::new();
        let coord_home = dir_or_temp(o.coord_home, &mut dirs);
        let dashboard_home = dir_or_temp(o.dashboard_home, &mut dirs);
        if o.seed {
            make_home(&coord_home);
        }
        let paths = Paths::new(&coord_home, Some(dashboard_home.clone()));
        patch_config(&paths, &o.config);
        let mut opts = ServeOptions::new(paths);
        opts.port = Some(0);
        opts.sync = o.sync;
        opts.mode = ServeMode::of(o.shadow, false);
        opts.heartbeat = o.heartbeat;
        opts.web_root = Some(dashboard_home.join("no-web-build"));
        opts.procs.enabled = false;
        opts.accounts.enabled = false;
        opts.worktrees.timers = false;
        opts.cache.enabled = false;
        opts.targets.enabled = false;
        opts.records.consumers = argus_server::ConsumerSource::Off;
        opts.run_service.stale_timer = false;
        let wake_clock = (o.wakes == Wakes::Manual).then(|| ManualClock::at(now_ms()));
        if let Some(clock) = &wake_clock {
            opts.wake.timer = false;
            opts.wake.clock = Some(Arc::new(clock.clone()));
        }
        if let Some(tweak) = &o.tweak {
            tweak(&mut opts);
        }
        let handle = tokio::time::timeout(Duration::from_secs(30), serve(opts))
            .await
            .expect("the test server starts within 30 s")
            .expect("the test server starts");
        let svc = Arc::clone(&handle.svc);
        TestServer {
            url: handle.url.clone(),
            port: handle.port,
            token: svc.token(),
            coord_home,
            dashboard_home,
            svc,
            wake_clock,
            handle: Some(handle),
            dirs,
        }
    }

    /// Sends a request.
    pub async fn send(&self, req: Request) -> Reply {
        request(self.port, &req).await
    }

    /// A GET.
    pub async fn get(&self, path: &str) -> Reply {
        self.send(Request::new("GET", path)).await
    }

    /// A JSON write (`POST`, `PUT`...).
    pub async fn write(&self, method: &str, path: &str, body: &Value) -> Reply {
        self.send(Request::new(method, path).json(body)).await
    }

    /// The headers a browser page's write carries.
    #[must_use]
    pub fn page(&self, req: Request) -> Request {
        req.header("Origin", &self.url)
            .header("Sec-Fetch-Site", "same-origin")
    }

    /// The valid bearer added.
    #[must_use]
    pub fn bearer(&self, req: Request) -> Request {
        req.header("Authorization", &format!("Bearer {}", self.token))
    }

    /// Runs one pass of the wake engine, after reading every board again (the full refresh a
    /// lagged delta listener gets), so a save made just before is seen even when the listener
    /// task has not applied its delta yet. A late delta then applies over the same board. The
    /// windows that are due close, then the registry,
    /// the reminders and the prune that are due run.
    ///
    /// # Panics
    /// When the server was not started with `Wakes::Manual`.
    pub fn tick_wakes(&self) {
        assert!(
            self.wake_clock.is_some(),
            "tick_wakes needs TestOptions::wakes"
        );
        let wake = self.svc.wake.as_ref().expect("the wake service runs");
        let mut wake = wake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        wake.on_missed();
        wake.tick();
    }

    /// Moves the wake clock forward by `ms`, then runs one pass of the engine.
    ///
    /// # Panics
    /// When the server was not started with `Wakes::Manual`.
    pub fn advance_wakes(&self, ms: i64) {
        let clock = self
            .wake_clock
            .as_ref()
            .expect("advance_wakes needs TestOptions::wakes");
        clock.advance(ms);
        self.tick_wakes();
    }

    /// Opens a stream.
    pub async fn sse(&self, path: &str) -> SseReader {
        self.sse_with(Request::new("GET", path)).await
    }

    /// Opens a stream with extra headers.
    pub async fn sse_with(&self, req: Request) -> SseReader {
        SseReader::open(self.port, &req.header("Accept", "text/event-stream")).await
    }

    /// The board file of a key, parsed. While the board truth runs, the file lags its commits
    /// by design, so this first waits until the truth has flushed every commit made so far.
    ///
    /// # Panics
    /// When there is no such board, or the truth does not flush it within 10 s.
    #[must_use]
    pub fn board(&self, key: &str) -> Value {
        self.await_flush(key);
        read_json(&self.coord_home.join(key).join("board.json"))
    }

    /// Waits until the truth installed for this home, if any, has written the key's last
    /// commit to `board.json`.
    fn await_flush(&self, key: &str) {
        let Some(truth) = lookup(&self.coord_home) else {
            return;
        };
        let Some(seq) = truth.seq(key) else {
            return;
        };
        let until = Instant::now() + Duration::from_secs(10);
        while !truth.flushed(key, seq) {
            assert!(Instant::now() < until, "the truth never flushed {key}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Stops the server; the homes are removed unless `keep`.
    ///
    /// # Panics
    /// When the server does not stop within 10 s.
    pub async fn stop(mut self, keep: bool) -> (PathBuf, PathBuf) {
        if let Some(h) = self.handle.take() {
            tokio::time::timeout(Duration::from_secs(10), h.stop())
                .await
                .expect("the server stops within 10 s");
        }
        if keep {
            for d in self.dirs.drain(..) {
                let _ = d.keep();
            }
        }
        (self.coord_home.clone(), self.dashboard_home.clone())
    }
}

/// A JSON file, parsed.
///
/// # Panics
/// When it is missing or not JSON.
#[must_use]
pub fn read_json(file: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(file).expect("json file")).expect("valid json")
}
