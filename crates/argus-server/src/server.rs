//! Boot and shutdown: config, log, database, bus links, sync, routes, the listener on
//! `127.0.0.1` (and the localhost door and the front door of the local names, when they are on), the pid file and the hourly prune. Shutdown ends the streams, lets requests
//! finish for a second, stops sync and removes the pid file.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use argus_core::clock::now_iso;
use argus_core::config::{ConfigError, HOST, load_config};
use argus_core::log::{LOG_MAX_BYTES, Logger};
use argus_core::redact::Redactor;
use argus_core::remote::Switch;
use argus_core::{Bus, Config, Paths};
use argus_native::TrayFiles;
use argus_overlord::ports::ApprovalStore;
use argus_store::{Db, PruneOptions, StoreError};
use argus_sync::{RunsView, ScopeQueue};
use serde_json::json;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::adapters::overlord::approvals::SqlApprovals;
use crate::adapters::overlord::gate::ApprovalGate;
use crate::first_start;
use crate::gate::{App, dispatch};
use crate::instance::{read_pid_file, running_instance, write_pid_file};
use crate::legacy_lead;
use crate::local_names::{self, Front, LocalNamesOptions};
use crate::localhost_door;
use crate::security::LoginCodes;
use crate::serve_mode::ServeMode;
use crate::services::tasks::Tasks;
use crate::services::{activity, compose};
use crate::sse::Fanout;
use crate::web::WebAssets;
use crate::{
    AccountsOptions, AgentsOptions, CacheOptions, NotifyOptions, ProcsOptions, RecordsOptions,
    Router, RunsOptions, Services, TargetOptions, WakeOptions, WorktreesOptions, routes,
};
use crate::{preview, shadow};

const PRUNE_EVERY: Duration = Duration::from_secs(3600);
const FORCE_AFTER: Duration = Duration::from_secs(1);

/// How to start.
#[derive(Clone)]
pub struct ServeOptions {
    /// The data folders.
    pub paths: Paths,
    /// A port that overrides the config's without being saved (0 picks a free one).
    pub port: Option<u16>,
    /// The SSE heartbeat.
    pub heartbeat: Duration,
    /// A folder to serve the web build from instead of the embedded one.
    pub web_root: Option<PathBuf>,
    /// Run the sync service.
    pub sync: bool,
    /// Live, shadow (no board writes) or preview (a copied home with board writes and no
    /// outward effect, refused on the live boards).
    pub mode: ServeMode,
    /// The Node dashboard home a shadow copies its database, config and process rules from.
    pub shadow_seed: Option<PathBuf>,
    /// The live boards folder a preview refuses; `None` is the default `~/.coord`. A test
    /// names a throwaway folder.
    pub live_coord_home: Option<PathBuf>,
    /// Also print the log to stderr.
    pub echo_log: bool,
    /// Run counts for the cards.
    pub runs: Option<Arc<dyn RunsView>>,
    /// The process monitor.
    pub procs: ProcsOptions,
    /// The Claude accounts.
    pub accounts: AccountsOptions,
    /// The run service and the launcher wakes.
    pub run_service: RunsOptions,
    /// The worktree scanner.
    pub worktrees: WorktreesOptions,
    /// The build cache prune.
    pub cache: CacheOptions,
    /// The cargo target prune.
    pub targets: TargetOptions,
    /// The release store, check runs and local package registry.
    pub records: RecordsOptions,
    /// The wake service (it needs the sync service).
    pub wake: WakeOptions,
    /// Which sub-agent services run.
    pub agents: AgentsOptions,
    /// The notifications to the owner.
    pub notify: NotifyOptions,
    /// The ports of the local names, when `localNames` is on in the config.
    pub local_names: LocalNamesOptions,
    /// The port of the localhost door on `127.0.0.1` (0 picks a free one); `None` leaves the
    /// door off, which is what tests want. The `argus serve` verb sets port 80.
    pub localhost_door_port: Option<u16>,
}

impl ServeOptions {
    /// Defaults for a home: sync on, 15 s heartbeat, the embedded build.
    #[must_use]
    pub fn new(paths: Paths) -> Self {
        ServeOptions {
            paths,
            port: None,
            heartbeat: Duration::from_secs(15),
            web_root: None,
            sync: true,
            mode: ServeMode::Live,
            shadow_seed: None,
            live_coord_home: None,
            echo_log: false,
            runs: None,
            procs: ProcsOptions::default(),
            accounts: AccountsOptions::default(),
            run_service: RunsOptions::default(),
            worktrees: WorktreesOptions::default(),
            cache: CacheOptions::default(),
            targets: TargetOptions::default(),
            records: RecordsOptions::default(),
            wake: WakeOptions::default(),
            agents: AgentsOptions::default(),
            notify: NotifyOptions::default(),
            local_names: LocalNamesOptions::default(),
            localhost_door_port: None,
        }
    }
}

/// Why the server did not start.
#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    /// The config was refused.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// The database could not open.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// Another server of this home answers.
    #[error("the dashboard is already running (pid {pid}, port {port})")]
    AlreadyRunning {
        /// Its pid.
        pid: u32,
        /// Its port.
        port: u16,
    },
    /// The port is taken.
    #[error("port {0} is in use by another program (or a dashboard of another DASHBOARD_HOME)")]
    PortInUse(u16),
    /// A preview may not start on the live boards.
    #[error("{0}")]
    PreviewRefused(String),
    /// The board ids migration is running.
    #[error(
        "the boards are being migrated ({0} exists): wait for `coord migrate` to finish, or delete the file if no migration runs"
    )]
    Migrating(PathBuf),
    /// A file could not be written.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// A running server.
pub struct ServerHandle {
    /// `http://127.0.0.1:<port>`.
    pub url: String,
    /// The port.
    pub port: u16,
    /// The services.
    pub svc: Arc<Services>,
    task: JoinHandle<()>,
}

impl ServerHandle {
    /// Stops the server and waits for its shutdown.
    pub async fn stop(self) {
        self.svc.stop.cancel();
        let _ = self.task.await;
    }

    /// Waits until the server stops (a shutdown request, or [`Self::stop`]).
    pub async fn wait(self) {
        let _ = self.task.await;
    }
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).unwrap_or_default();
    argus_core::config::hex(&b)
}

async fn checked_config(paths: &Paths, port: Option<u16>) -> Result<Config, ServeError> {
    std::fs::create_dir_all(&paths.home)?;
    let config = load_config(paths, port)?;
    let token = config.require_token.then_some(config.token.as_str());
    match running_instance(&paths.pid_file, token).await {
        Some(live) => Err(ServeError::AlreadyRunning {
            pid: live.pid,
            port: live.port,
        }),
        None => Ok(config),
    }
}

struct Core {
    paths: Paths,
    config: Arc<RwLock<Config>>,
    log: Arc<Logger>,
    bus: Bus,
    db: Arc<Db>,
}

async fn open_core(opts: &ServeOptions) -> Result<Core, ServeError> {
    let paths = opts.paths.clone();
    match opts.mode {
        ServeMode::Shadow => shadow::prepare(&paths, opts.shadow_seed.as_deref())?,
        ServeMode::Preview => preview::prepare(&paths, opts.live_coord_home.as_deref())?,
        ServeMode::Live => {}
    }
    let config = checked_config(&paths, opts.port).await?;
    if opts.mode == ServeMode::Live {
        first_start::back_up_node_database(&paths)?;
    }
    let log = Arc::new(
        Logger::new(
            paths.logs.join("server.log"),
            Redactor::new(std::slice::from_ref(&config.token)),
            LOG_MAX_BYTES,
        )
        .echo(opts.echo_log),
    );
    if opts.mode == ServeMode::Shadow {
        for finding in shadow::board_findings(&paths.coord_home) {
            log.error("board file damaged", json!({ "finding": finding }));
        }
    }
    let bus = Bus::new();
    let db = Arc::new(Db::open(&paths.db, bus.clone())?);
    legacy_lead::migrate(&paths.home, &db);
    Ok(Core {
        paths,
        config: Arc::new(RwLock::new(config)),
        log,
        bus,
        db,
    })
}

/// The approval gate of the hosted Overlord, over its table when the table can be made.
fn approval_gate(db: &Arc<Db>) -> Arc<ApprovalGate> {
    let store = SqlApprovals::open(Arc::clone(db))
        .ok()
        .map(|s| Arc::new(s) as Arc<dyn ApprovalStore>);
    Arc::new(ApprovalGate::new(store))
}

fn assemble(core: Core, opts: &ServeOptions) -> Result<Services, ServeError> {
    let Core {
        paths,
        config,
        log,
        bus,
        db,
    } = core;
    let instance = random_hex(8);
    db.kv_set("instance", &instance)?;
    let fanout = Arc::new(Fanout::default());
    let links = fanout.link(&bus);
    let approvals = approval_gate(&db);
    Ok(Services {
        config,
        env_port: opts.port,
        tray: TrayFiles::new(&paths.home),
        remote: Arc::new(Switch::new(&paths.coord_home)),
        paths,
        activity: activity::build(&db, &log),
        db,
        bus,
        log,
        sync: None,
        queue: ScopeQueue::new(),
        runs: None,
        launcher_stale: None,
        wake: None,
        agent_watcher: None,
        agent_reaper: None,
        agent_reconciler: None,
        procs: None,
        accounts: None,
        worktrees: None,
        cache: None,
        targets: None,
        records: None,
        notify: None,
        notifier: None,
        instance,
        started_at: now_iso(),
        shadow: opts.mode.outward_off(),
        board_writes: opts.mode != ServeMode::Shadow,
        preview: opts.mode == ServeMode::Preview,
        heartbeat: opts.heartbeat,
        web: WebAssets::new(opts.web_root.clone()),
        fanout,
        mux: Arc::default(),
        run_logs: Arc::default(),
        overlord_feed: Arc::default(),
        streams: Arc::new(AtomicUsize::new(0)),
        codes: LoginCodes::default(),
        stop: CancellationToken::new(),
        coord_ready: AtomicBool::new(false),
        tasks: Tasks::new(opts),
        port: AtomicU16::new(0),
        names: OnceLock::new(),
        localhost_door: OnceLock::new(),
        overlord: crate::services::overlord::running::Running::default(),
        overlord_approvals: approvals,
        links: Mutex::new(links),
    })
}

/// The options with the markers of the home applied: a home marked `"shadow": true` in its
/// `config.json` always runs in shadow mode, and one marked `"preview": true` in preview mode,
/// whatever way the server was started. Shadow outranks preview: it writes nothing.
fn marked_by_home(opts: &ServeOptions) -> ServeOptions {
    let mut opts = opts.clone();
    let shadow = opts.mode == ServeMode::Shadow || shadow::marked(&opts.paths.config);
    let preview = opts.mode == ServeMode::Preview || preview::marked(&opts.paths.config);
    opts.mode = ServeMode::of(shadow, preview);
    opts
}

async fn build(opts: &ServeOptions) -> Result<Services, ServeError> {
    let opts = &marked_by_home(opts);
    let mut svc = assemble(open_core(opts).await?, opts)?;
    compose::build_all(&mut svc, opts);
    Ok(svc)
}

async fn bind(port: u16) -> Result<TcpListener, ServeError> {
    TcpListener::bind((HOST, port)).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::AddrInUse {
            ServeError::PortInUse(port)
        } else {
            e.into()
        }
    })
}

fn prune(svc: &Services) {
    if let Err(e) = svc.db.docs().prune(PruneOptions::default()) {
        svc.log
            .warn("prune failed", json!({ "err": e.to_string() }));
    }
}

fn spawn_prune(svc: &Arc<Services>) {
    let svc = Arc::clone(svc);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = tokio::time::sleep(PRUNE_EVERY) => prune(&svc),
                () = svc.stop.cancelled() => return,
            }
        }
    });
}

fn close(svc: &Services) {
    svc.log.info("stopping", json!({}));
    compose::stop_all(svc);
    svc.db.checkpoint();
    if read_pid_file(&svc.paths.pid_file).is_some_and(|r| r.instance == svc.instance) {
        let _ = std::fs::remove_file(&svc.paths.pid_file);
    }
}

/// Serves the app on a listener until the server stops.
async fn serve_app(listener: TcpListener, app: Arc<App>) {
    let svc = Arc::clone(&app.svc);
    let make = axum::Router::new()
        .fallback(dispatch)
        .with_state(app)
        .into_make_service_with_connect_info::<SocketAddr>();
    let signal = async move {
        svc.stop.cancelled().await;
        svc.fanout.close_all();
        svc.mux.close_all();
    };
    let _ended = axum::serve(listener, make)
        .with_graceful_shutdown(signal)
        .into_future()
        .await;
}

async fn run(listener: TcpListener, doors: Vec<TcpListener>, svc: Arc<Services>) {
    let mut router = Router::new();
    routes::register_all(&mut router);
    let app = Arc::new(App {
        router,
        svc: Arc::clone(&svc),
    });
    let at_doors: Vec<_> = doors
        .into_iter()
        .map(|door| tokio::spawn(serve_app(door, Arc::clone(&app))))
        .collect();
    let served = serve_app(listener, app);
    let stop = svc.stop.clone();
    tokio::select! {
        () = served => {}
        () = async { stop.cancelled().await; tokio::time::sleep(FORCE_AFTER).await } => {}
    }
    for at_door in at_doors {
        at_door.abort();
    }
    routes::coord_run::quiesce(&svc).await;
    close(&svc);
}

fn refuse_while_migrating(coord_home: &Path) -> Result<(), ServeError> {
    let marker = coord_home.join("MIGRATING");
    if marker.exists() {
        return Err(ServeError::Migrating(marker));
    }
    Ok(())
}

/// Starts the server.
///
/// # Errors
/// A refused config, an unopenable database, a running server of this home, a taken port, or a
/// board migration under way.
pub async fn serve(opts: ServeOptions) -> Result<ServerHandle, ServeError> {
    refuse_while_migrating(&opts.paths.coord_home)?;
    let svc = build(&opts).await?;
    let listener = match bind(svc.config().port).await {
        Ok(l) => l,
        Err(e) => {
            svc.db.checkpoint();
            return Err(e);
        }
    };
    let port = listener.local_addr()?.port();
    svc.port.store(port, std::sync::atomic::Ordering::SeqCst);
    let front = if svc.preview {
        None
    } else {
        local_names::bind(&svc, &opts.local_names).await
    };
    if let Some(front) = &front {
        let _set = svc.names.set(front.live.clone());
    }
    let localhost =
        localhost_door::open(&svc, opts.localhost_door_port.filter(|_| !svc.preview)).await;
    let door_port = svc.localhost_door();
    write_pid_file(
        &svc.paths.pid_file,
        port,
        &svc.started_at,
        &svc.instance,
        door_port,
    )?;
    let svc = Arc::new(svc);
    compose::start_all(&svc).await;
    prune(&svc);
    spawn_prune(&svc);
    svc.log.info("listening", json!({ "port": port, "pid": std::process::id(), "sync": svc.sync.is_some(), "shadow": !svc.board_writes, "preview": svc.preview }));
    let names_door = front.map(
        |Front {
             listener,
             responder,
             ..
         }| {
            local_names::spawn_dns(&svc, responder);
            listener
        },
    );
    let doors = names_door.into_iter().chain(localhost).collect();
    let task = tokio::spawn(run(listener, doors, Arc::clone(&svc)));
    Ok(ServerHandle {
        url: format!("http://{HOST}:{port}"),
        port,
        svc,
        task,
    })
}
