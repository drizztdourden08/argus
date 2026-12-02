//! `POST /api/coord/run`: a served verb answers what the same call answers in-process, and every
//! refusal (a page, another version, another home, a verb the CLI keeps, recovery) runs nothing.
// test-tag: critical

use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;

use argus_coord::client::served_protocol::{CRATE_VERSION, PATH, PROTOCOL, VERSION_HEADER};
use argus_coord::{Env, Invocation};
use argus_testkit::{Reply, Request, TestOptions, TestServer};
use serde_json::{Value, json};
use tempfile::TempDir;

struct Rig {
    server: TestServer,
    checkout: TempDir,
}

async fn rig() -> Rig {
    let server = TestServer::start(TestOptions {
        seed: true,
        ..TestOptions::default()
    })
    .await;
    let checkout = tempfile::tempdir().expect("checkout");
    fs::write(
        checkout.path().join(".ai-config.json"),
        r#"{"projectKey":"alpha"}"#,
    )
    .expect("wire");
    Rig { server, checkout }
}

fn home_of(rig: &Rig) -> String {
    rig.server.coord_home.to_string_lossy().into_owned()
}

fn body(rig: &Rig, argv: &[&str], stdin: &str, home: &str) -> Value {
    json!({
        "v": PROTOCOL,
        "argv": argv,
        "cwd": rig.checkout.path().to_string_lossy(),
        "env": { "COORD_HOME": home },
        "stdin": stdin,
        "home": home,
    })
}

fn request(body: &Value) -> Request {
    Request::new("POST", PATH)
        .header(VERSION_HEADER, CRATE_VERSION)
        .json(body)
}

async fn post(rig: &Rig, body: &Value) -> Reply {
    rig.server.send(request(body)).await
}

/// The call run in-process on the server's own home: code, stdout and stderr.
fn local(rig: &Rig, argv: &[&str], stdin: &str) -> (i32, String, String) {
    let env = Env::of(&[("COORD_HOME", &home_of(rig))]);
    let cwd = Path::new(rig.checkout.path()).to_path_buf();
    let (mut inv, out, err) = Invocation::captured(argv, env, cwd, stdin);
    let code = argus_coord::run(&mut inv);
    (code, out.text(), err.text())
}

fn answer(reply: &Reply) -> (i32, String, String) {
    assert_eq!(reply.status, 200, "{}", reply.text());
    let v = reply.json();
    let code = i32::try_from(v["code"].as_i64().expect("code")).expect("exit code");
    let text = |k: &str| v[k].as_str().expect(k).to_owned();
    (code, text("stdout"), text("stderr"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_served_verb_answers_what_the_same_call_answers_in_process() {
    let rig = rig().await;
    let argv = ["item", "list"];
    let served = answer(&post(&rig, &body(&rig, &argv, "", &home_of(&rig))).await);
    assert_eq!(served, local(&rig, &argv, ""));
    assert_eq!(served.0, 0, "{}", served.2);
    assert!(served.1.contains("I-1"), "{}", served.1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_reads_its_payload_from_the_stdin_of_the_request() {
    let rig = rig().await;
    let payload = json!({
        "tool_name": "Bash", "tool_input": { "command": "ls" },
        "session_id": "s-coord-run", "cwd": rig.checkout.path().to_string_lossy(),
    })
    .to_string();
    let argv = ["hook", "tool"];
    let served = answer(&post(&rig, &body(&rig, &argv, &payload, &home_of(&rig))).await);
    assert_eq!(served.0, 0, "{}", served.2);
    assert!(served.1.contains("placeholder thread"), "{}", served.1);
    // The served visit put the session on the board, so the same payload run in process again
    // finds it there and says nothing: the server read the session from the request's stdin.
    assert_eq!(
        local(&rig, &argv, &payload),
        (0, String::new(), String::new())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_is_refused_whatever_it_sends() {
    let rig = rig().await;
    let b = body(&rig, &["item", "list"], "", &home_of(&rig));
    let page = rig.server.page(request(&b));
    assert_eq!(rig.server.send(page).await.status, 403);
    let site = request(&b).header("Sec-Fetch-Site", "none");
    assert_eq!(rig.server.send(site).await.status, 403);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_or_no_version_is_a_conflict() {
    let rig = rig().await;
    let b = body(&rig, &["item", "list"], "", &home_of(&rig));
    let other = Request::new("POST", PATH)
        .header(VERSION_HEADER, "0.0.0-other")
        .json(&b);
    assert_eq!(rig.server.send(other).await.status, 409);
    let none = Request::new("POST", PATH).json(&b);
    assert_eq!(rig.server.send(none).await.status, 409);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_home_is_a_conflict_and_runs_nothing() {
    let rig = rig().await;
    let elsewhere = tempfile::tempdir().expect("other home");
    let home = elsewhere.path().to_string_lossy().into_owned();
    let reply = post(&rig, &body(&rig, &["item", "list"], "", &home)).await;
    assert_eq!(reply.status, 409, "{}", reply.text());
    assert_eq!(fs::read_dir(elsewhere.path()).expect("dir").count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_verb_the_cli_keeps_is_a_conflict() {
    let rig = rig().await;
    let reply = post(&rig, &body(&rig, &["remote"], "", &home_of(&rig))).await;
    assert_eq!(reply.status, 409, "{}", reply.text());
}

#[tokio::test(flavor = "multi_thread")]
async fn while_the_board_recovers_the_route_answers_503() {
    let rig = rig().await;
    rig.server.svc.coord_ready.store(false, Ordering::SeqCst);
    let reply = post(&rig, &body(&rig, &["item", "list"], "", &home_of(&rig))).await;
    assert_eq!(reply.status, 503, "{}", reply.text());
    rig.server.svc.coord_ready.store(true, Ordering::SeqCst);
    assert_eq!(
        post(&rig, &body(&rig, &["item", "list"], "", &home_of(&rig)))
            .await
            .status,
        200
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn in_shadow_mode_the_route_answers_503() {
    let server = TestServer::start(TestOptions {
        seed: true,
        shadow: true,
        ..TestOptions::default()
    })
    .await;
    let rig = Rig {
        server,
        checkout: tempfile::tempdir().expect("checkout"),
    };
    let reply = post(&rig, &body(&rig, &["item", "list"], "", &home_of(&rig))).await;
    assert_eq!(reply.status, 503, "{}", reply.text());
}
