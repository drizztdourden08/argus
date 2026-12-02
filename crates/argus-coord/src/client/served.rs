//! The served path of `argus coord`: the whole verb runs inside the running server, which holds the
//! board in memory. Every refusal that proves nothing ran (no server, another version, recovery)
//! returns `None` and the caller runs the verb on the files. Once the request is sent, the call
//! never runs locally again: it might be running there.

use std::io::{Cursor, Read, Write};
use std::time::Duration;

use argus_core::Paths;
use ureq::http::Request;

use super::config::{dashboard_config, pid_port, read_json};
use super::http::ClientError;
use super::served_guard::in_truth_commit;
use super::served_protocol::{
    CRATE_VERSION, PATH, PROTOCOL, ServedReply, ServedRequest, VERSION_HEADER, filter_env,
};
use crate::cli::{Invocation, is_hook, is_served};
use crate::verbs::hook::alive::pid_alive;

/// How long a connect may take before the verb runs on the files.
pub const CONNECT_TIMEOUT: Duration = Duration::from_millis(200);

/// How long a served call may run.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(120);

/// How long a hook may wait: a hook never holds a Claude session.
pub const HOOK_REPLY_TIMEOUT: Duration = Duration::from_secs(3);

/// Statuses that prove nothing ran: another home or version, recovery, a gate refusal, a server
/// without the route.
const NOTHING_RAN: [u16; 5] = [403, 404, 405, 409, 503];

/// Whether `argus coord` may ask the server at all: not in a truth commit, not forced local, not
/// switched off in `config.json`, a served verb, and a `server.pid` naming a live process.
#[must_use]
pub fn eligible(inv: &Invocation, paths: &Paths) -> bool {
    !in_truth_commit()
        && inv.env.get("ARGUS_COORD_LOCAL") != Some("1")
        && is_served(&inv.argv)
        && read_json(&paths.config).is_none_or(|c| c["coordServer"] != false)
        && server_alive(paths)
}

fn server_alive(paths: &Paths) -> bool {
    read_json(&paths.pid_file)
        .and_then(|p| p["pid"].as_u64())
        .and_then(|pid| u32::try_from(pid).ok())
        .is_some_and(|pid| pid > 0 && pid_alive(pid))
}

/// Reads a hook's standard input and puts it back so a local run still sees it.
fn take_stdin(inv: &mut Invocation) -> String {
    if !is_hook(&inv.argv) {
        return String::new();
    }
    let mut bytes = Vec::new();
    inv.stdin.read_to_end(&mut bytes).ok();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    inv.stdin = Box::new(Cursor::new(bytes));
    text
}

fn request_of(inv: &Invocation, paths: &Paths, stdin: String) -> ServedRequest {
    ServedRequest {
        v: PROTOCOL,
        argv: inv.argv.clone(),
        cwd: inv.cwd.to_string_lossy().into_owned(),
        env: filter_env(&inv.env),
        stdin,
        home: paths.coord_home.to_string_lossy().into_owned(),
    }
}

/// What came of one request.
enum Sent {
    /// The server did not run it: the verb runs on the files.
    NotRun,
    /// The server ran it.
    Ran(ServedReply),
    /// The request went out and no usable answer came back.
    Lost,
}

fn never_sent(e: &ureq::Error) -> bool {
    use ureq::Timeout::{Connect, Resolve};
    match e {
        ureq::Error::ConnectionFailed | ureq::Error::HostNotFound => true,
        ureq::Error::Timeout(t) => matches!(t, Connect | Resolve),
        ureq::Error::Io(io) => io.kind() == std::io::ErrorKind::ConnectionRefused,
        _ => false,
    }
}

fn post(port: u16, token: Option<&str>, body: String, limits: (Duration, Duration)) -> Sent {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .proxy(None)
        .timeout_connect(Some(limits.0))
        .timeout_global(Some(limits.1))
        .build()
        .into();
    let mut builder = Request::builder()
        .method("POST")
        .uri(format!("http://127.0.0.1:{port}{PATH}"))
        .header("content-type", "application/json")
        .header(VERSION_HEADER, CRATE_VERSION);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    let Ok(request) = builder.body(body) else {
        return Sent::NotRun;
    };
    let response = match agent.run(request) {
        Ok(response) => response,
        Err(e) if never_sent(&e) => return Sent::NotRun,
        Err(_) => return Sent::Lost,
    };
    if NOTHING_RAN.contains(&response.status().as_u16()) {
        return Sent::NotRun;
    }
    let mut text = String::new();
    let read = response.into_body().into_reader().read_to_string(&mut text);
    match read
        .ok()
        .and_then(|_| serde_json::from_str::<ServedReply>(&text).ok())
    {
        Some(reply) => Sent::Ran(reply),
        None => Sent::Lost,
    }
}

fn pass_through(inv: &mut Invocation, reply: &ServedReply) -> i32 {
    inv.stdout.write_all(reply.stdout.as_bytes()).ok();
    inv.stderr.write_all(reply.stderr.as_bytes()).ok();
    reply.code
}

/// A call that may be running in the server: a hook stays silent, any other verb says so.
fn lost(inv: &mut Invocation, secs: u64) -> i32 {
    if is_hook(&inv.argv) {
        return 0;
    }
    inv.warn(&ClientError::Timeout(secs).to_string());
    1
}

/// Runs the call in the server when it may and can. `None` means nothing ran: run it locally
/// (the standard input of a hook is still there to read).
pub fn serve_within(inv: &mut Invocation, connect: Duration, reply: Duration) -> Option<i32> {
    let paths = inv.env.paths(&inv.cwd);
    if !eligible(inv, &paths) {
        return None;
    }
    let port = pid_port(&paths)?;
    let token = dashboard_config(&paths).and_then(|c| c.token);
    let stdin = take_stdin(inv);
    let body = serde_json::to_string(&request_of(inv, &paths, stdin)).ok()?;
    match post(port, token.as_deref(), body, (connect, reply)) {
        Sent::NotRun => None,
        Sent::Ran(answer) => Some(pass_through(inv, &answer)),
        Sent::Lost => Some(lost(inv, reply.as_secs())),
    }
}

/// [`serve_within`] with the standard limits.
pub fn serve(inv: &mut Invocation) -> Option<i32> {
    serve_within(inv, CONNECT_TIMEOUT, reply_limit(&inv.argv))
}

/// The reply limit of a call: short for a hook, long for any other verb.
#[must_use]
pub fn reply_limit(argv: &[String]) -> Duration {
    if is_hook(argv) {
        HOOK_REPLY_TIMEOUT
    } else {
        REPLY_TIMEOUT
    }
}
