//! The board truth tables: byte-identical round trip, only changed rows written, state.
//! Keep rule: K3.
// test-tag: standard

use argus_store::rusqlite::Connection;
use argus_store::{MIGRATIONS, commit, diff_boards, join, load, mark_exported, read_state, split};
use serde_json::{Value, json};

fn conn() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    for m in MIGRATIONS {
        conn.execute_batch(m).unwrap();
    }
    conn
}

fn text(board: &Value) -> String {
    format!("{}\n", serde_json::to_string_pretty(board).unwrap())
}

fn thread(name: &str, last_seen: &str) -> Value {
    json!({"name": name, "lastSeen": last_seen, "notes": ["a", "b"], "n": 1.5, "off": null})
}

fn board() -> Value {
    json!({
        "project": "alpha",
        "schema": 3,
        "tags": ["x", "y"],
        "empty": {},
        "updatedAt": "2026-12-02T10:00:00Z",
        "threads": {"lead": thread("lead", "t0"), "w1": thread("w1", "t0"), "w2": thread("w2", "t0")},
        "items": {"I-2": {"title": "two", "status": "doing"}, "I-1": {"title": "one", "status": "open"}},
        "counters": {"I": 2, "A": 0}
    })
}

#[test]
fn a_committed_board_loads_byte_identical() {
    let c = conn();
    let b = board();
    commit(&c, "alpha", None, &b).unwrap();
    let back = load(&c, "alpha").unwrap().unwrap();
    assert_eq!(text(&back), text(&b));
}

#[test]
fn split_and_join_keep_every_key_and_its_order() {
    let b = board();
    assert_eq!(text(&join(split(&b).unwrap()).unwrap()), text(&b));
}

#[test]
fn removals_and_reorders_load_byte_identical() {
    let c = conn();
    let first = board();
    commit(&c, "alpha", None, &first).unwrap();
    let mut second = first.clone();
    second["threads"]
        .as_object_mut()
        .unwrap()
        .shift_remove("w1");
    second["items"] = json!({"I-1": {"title": "one", "status": "done"}, "I-3": {"title": "new"}, "I-2": {"title": "two", "status": "doing"}});
    second.as_object_mut().unwrap().shift_remove("tags");
    second["extra"] = json!({"k": [1, 2]});
    commit(&c, "alpha", Some(&first), &second).unwrap();
    assert_eq!(text(&load(&c, "alpha").unwrap().unwrap()), text(&second));
}

#[test]
fn a_heartbeat_touches_at_most_two_rows() {
    let c = conn();
    let first = board();
    commit(&c, "alpha", None, &first).unwrap();
    let mut beat = first.clone();
    beat["threads"]["w1"] = thread("w1", "t1");
    beat["updatedAt"] = json!("2026-12-02T10:00:05Z");
    let diff = diff_boards(Some(&first), &beat).unwrap();
    assert_eq!(diff.touched(), 2);
    commit(&c, "alpha", Some(&first), &beat).unwrap();
    let rewritten: i64 = c
        .query_row("SELECT count(*) FROM board_docs WHERE seq = 2", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(rewritten, 1);
    assert_eq!(text(&load(&c, "alpha").unwrap().unwrap()), text(&beat));
}

#[test]
fn an_unchanged_commit_writes_nothing_and_keeps_seq() {
    let c = conn();
    let b = board();
    assert_eq!(commit(&c, "alpha", None, &b).unwrap(), 1);
    assert_eq!(commit(&c, "alpha", Some(&b), &b).unwrap(), 1);
    assert_eq!(read_state(&c, "alpha").unwrap().unwrap().seq, 1);
}

#[test]
fn a_board_never_committed_loads_as_none_and_scopes_are_apart() {
    let c = conn();
    commit(&c, "alpha", None, &board()).unwrap();
    assert_eq!(load(&c, "beta").unwrap(), None);
    assert_eq!(read_state(&c, "beta").unwrap(), None);
}

#[test]
fn marking_an_export_records_the_file_and_the_seq() {
    let c = conn();
    commit(&c, "alpha", None, &board()).unwrap();
    mark_exported(&c, "alpha", 120, 5_000, "abc").unwrap();
    let state = read_state(&c, "alpha").unwrap().unwrap();
    assert_eq!(state.exported_seq, state.seq);
    assert_eq!((state.exported_len, state.exported_mtime), (120, 5_000));
    assert_eq!(state.exported_sha.as_deref(), Some("abc"));
    let unstamped: i64 = c
        .query_row(
            "SELECT count(*) FROM board_docs d WHERE NOT EXISTS (SELECT 1 FROM board_exported e \
             WHERE e.scope = d.scope AND e.coll = d.coll AND e.id = d.id)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unstamped, 0);
}

#[test]
fn a_board_that_is_not_an_object_is_refused() {
    let c = conn();
    assert!(commit(&c, "alpha", None, &json!([1])).is_err());
}
