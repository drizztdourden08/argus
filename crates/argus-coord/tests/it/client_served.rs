//! The served client: which verbs go to the server, when it never connects, what a refusal does
//! and what a lost call does, against a tiny loopback listener on an ephemeral port.

// test-tag: standard

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::common::Home;
use argus_coord::client::served::{HOOK_REPLY_TIMEOUT, REPLY_TIMEOUT, reply_limit, serve_within};
use argus_coord::client::served_guard::set_in_truth_commit;
use argus_coord::client::served_protocol::filter_env;
use argus_coord::{Capture, Env, Invocation, cli::is_served};
use serde_json::json;

const CONNECT: Duration = Duration::from_millis(200);
const REPLY: Duration = Duration::from_millis(400);

fn words(argv: &[&str]) -> Vec<String> {
    argv.iter().map(|a| (*a).to_owned()).collect()
}

/// Writes `server.pid` for `pid` and `port`.
fn write_pid(h: &Home, pid: u32, port: u16) {
    fs::create_dir_all(h.dashboard_home()).unwrap();
    let record = json!({ "pid": pid, "port": port });
    fs::write(h.dashboard_home().join("server.pid"), record.to_string()).unwrap();
}

fn read_request(stream: &mut TcpStream) -> String {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut data = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        let n = stream.read(&mut chunk).unwrap();
        data.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&data).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let wanted = head
                .to_lowercase()
                .lines()
                .find_map(|l| {
                    l.strip_prefix("content-length: ")?
                        .trim()
                        .parse::<usize>()
                        .ok()
                })
                .unwrap_or(0);
            if body.len() >= wanted || n == 0 {
                return text;
            }
        }
        if n == 0 {
            return text;
        }
    }
}

/// Answers one connection with `(status line, body)`, or holds it open without an answer.
fn serve_once(answer: Option<(&'static str, String)>) -> (u16, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let seen = read_request(&mut stream);
        match answer {
            Some((status, body)) => {
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).unwrap();
            }
            None => thread::sleep(Duration::from_millis(1200)),
        }
        seen
    });
    (port, handle)
}

fn call(h: &Home, env: Env, argv: &[&str], stdin: &str) -> (Invocation, Capture) {
    let (inv, out, _err) = Invocation::captured(argv, env, h.path().to_path_buf(), stdin);
    (inv, out)
}

#[test]
fn the_env_filter_keeps_only_the_named_families() {
    let env = Env::of(&[
        ("COORD_HOME", "a"),
        ("ARGUS_X", "b"),
        ("CLAUDE_CODE_SESSION_ID", "c"),
        ("DASHBOARD_PORT", "d"),
        ("HOME", "e"),
        ("USERPROFILE", "f"),
        ("USERNAME", "g"),
        ("PATH", "h"),
        ("AWS_SECRET", "i"),
    ]);
    let kept: Vec<String> = filter_env(&env).into_keys().collect();
    assert_eq!(kept.len(), 7);
    assert!(!kept.contains(&"PATH".to_owned()));
    assert!(!kept.contains(&"AWS_SECRET".to_owned()));
}

#[test]
fn the_verb_table_splits_served_from_local() {
    let served: [&[&str]; 8] = [
        &["hook", "tool"],
        &["hook", "session-start"],
        &["item", "list"],
        &["thread", "list"],
        &["agent", "list"],
        &["entry", "x"],
        &["ask", "x"],
        &["--project", "p", "inbox"],
    ];
    for argv in served {
        assert!(is_served(&words(argv)), "{argv:?}");
    }
    let local: [&[&str]; 10] = [
        &["hook", "listen"],
        &["hook"],
        &["run", "x"],
        &["worktree", "x"],
        &["remote", "x"],
        &["dashboard", "x"],
        &["lead", "x"],
        &["wake", "x"],
        &["nonsense"],
        &[],
    ];
    for argv in local {
        assert!(!is_served(&words(argv)), "{argv:?}");
    }
}

#[test]
fn a_dead_pid_never_connects() {
    let h = Home::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    write_pid(&h, 4_000_000_000, listener.local_addr().unwrap().port());
    let (mut inv, _) = call(&h, h.env(), &["item", "list"], "");
    assert_eq!(serve_within(&mut inv, CONNECT, REPLY), None);
    assert!(listener.accept().is_err());
}

#[test]
fn the_local_switches_never_connect() {
    let h = Home::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    write_pid(
        &h,
        std::process::id(),
        listener.local_addr().unwrap().port(),
    );
    let forced = h.env_with("ARGUS_COORD_LOCAL", "1");
    let (mut inv, _) = call(&h, forced, &["item", "list"], "");
    assert_eq!(serve_within(&mut inv, CONNECT, REPLY), None);
    let config = h.dashboard_home().join("config.json");
    fs::write(&config, r#"{"coordServer":false}"#).unwrap();
    let (mut off, _) = call(&h, h.env(), &["item", "list"], "");
    assert_eq!(serve_within(&mut off, CONNECT, REPLY), None);
    fs::write(&config, "{}").unwrap();
    set_in_truth_commit(true);
    let (mut inside, _) = call(&h, h.env(), &["item", "list"], "");
    let guarded = serve_within(&mut inside, CONNECT, REPLY);
    set_in_truth_commit(false);
    assert_eq!(guarded, None);
    assert!(listener.accept().is_err());
}

#[test]
fn a_409_falls_back_and_keeps_the_hook_input() {
    let h = Home::new();
    let (port, seen) = serve_once(Some(("409 Conflict", "{}".to_owned())));
    write_pid(&h, std::process::id(), port);
    let (mut inv, _) = call(&h, h.env(), &["hook", "tool"], "{\"a\":1}");
    assert_eq!(serve_within(&mut inv, CONNECT, REPLY), None);
    let mut left = String::new();
    inv.stdin.read_to_string(&mut left).unwrap();
    assert_eq!(left, "{\"a\":1}");
    let head = seen.join().unwrap().to_lowercase();
    assert!(head.starts_with("post /api/coord/run "));
    assert!(head.contains("x-argus-coord: "));
}

#[test]
fn an_answer_is_written_through_with_its_code() {
    let h = Home::new();
    let body = json!({ "code": 3, "stdout": "hello\n", "stderr": "" }).to_string();
    let (port, _) = serve_once(Some(("200 OK", body)));
    write_pid(&h, std::process::id(), port);
    let (mut inv, out) = call(&h, h.env(), &["item", "list"], "");
    assert_eq!(serve_within(&mut inv, CONNECT, REPLY), Some(3));
    assert_eq!(out.text(), "hello\n");
}

#[test]
fn a_timeout_after_the_send_never_runs_locally() {
    let h = Home::new();
    let (port, _) = serve_once(None);
    write_pid(&h, std::process::id(), port);
    let (mut verb, _) = call(&h, h.env(), &["item", "list"], "");
    assert_eq!(serve_within(&mut verb, CONNECT, REPLY), Some(1));
    let (port, _) = serve_once(None);
    write_pid(&h, std::process::id(), port);
    let (mut hook, out) = call(&h, h.env(), &["hook", "tool"], "{}");
    assert_eq!(serve_within(&mut hook, CONNECT, REPLY), Some(0));
    assert_eq!(out.text().len(), 0);
}

#[test]
fn a_hook_waits_three_seconds_and_a_verb_two_minutes() {
    assert_eq!(reply_limit(&words(&["hook", "tool"])), HOOK_REPLY_TIMEOUT);
    assert_eq!(HOOK_REPLY_TIMEOUT, Duration::from_secs(3));
    assert_eq!(reply_limit(&words(&["item", "list"])), REPLY_TIMEOUT);
}
