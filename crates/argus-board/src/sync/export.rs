//! The board as page documents: every doc of the page collections, the portfolio cards and
//! dependencies when present, `meta/board`, and `launches/<name>` from the run definitions.

use std::path::Path;

use argus_core::clock::now_ms;
use argus_core::{Coll, DocChange};
use serde_json::{Map, Value, json};

use super::agent_docs::{public_agent, working_on};
use super::sections::BUILT_COLLECTIONS;
use crate::Board;
use crate::blocked::causes;
use crate::json::{display, obj, section, set};
use crate::launchers::{is_standalone, joined_bundle, usage_of};
use crate::names::display_name;
use crate::served::{is_master, served_by};

/// A field kept as it is, `null` when missing (`doc.x ?? null`).
fn nn(doc: &Value, key: &str) -> Value {
    doc[key].clone()
}

fn public_proof(p: &Value, proof_url: &dyn Fn(&Value) -> String) -> Value {
    let mut out = Map::new();
    for key in ["n", "caption", "option"] {
        if let Some(v) = p.get(key) {
            out.insert(key.to_owned(), v.clone());
        }
    }
    out.insert("at".into(), nn(p, "at"));
    let url = if crate::json::truthy(p, "file") {
        json!(proof_url(p))
    } else {
        nn(p, "url")
    };
    out.insert("url".into(), url);
    Value::Object(out)
}

fn public_test(doc: &Value, proof_url: &dyn Fn(&Value) -> String) -> Value {
    let proofs: Vec<Value> = doc["proofs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| public_proof(p, proof_url))
        .collect();
    let mut out = doc.clone();
    set(&mut out, "proofs", proofs);
    out
}

/// An entry as the page sees it: the pictures of a question or decision get their `url`; an
/// entry without any is passed on as it is.
fn public_entry(doc: &Value, proof_url: &dyn Fn(&Value) -> String) -> Value {
    let Some(images) = doc["images"].as_array() else {
        return doc.clone();
    };
    let shown: Vec<Value> = images.iter().map(|p| public_proof(p, proof_url)).collect();
    let mut out = doc.clone();
    set(&mut out, "images", shown);
    out
}

/// An item as the page sees it: with `blocked`, why it is blocked, and `agents`, the agents working
/// on it (both computed from the whole board and never kept on disk), its `images` with the `url` the page loads them from, and `servedBy`, the
/// counts of the builds and worktrees that serve it (only when something does).
fn public_item(
    doc: &Value,
    id: &str,
    board: &Board,
    proof_url: &dyn Fn(&Value) -> String,
) -> Value {
    let mut out = public_entry(doc, proof_url);
    set(&mut out, "blocked", json!(causes(board, id)));
    set(&mut out, "agents", working_on(board, id));
    let served = served_by(board, id);
    let (builds, closed, worktrees) = (
        served.builds.len(),
        served.closed.len(),
        served.worktree_links.len(),
    );
    if builds + closed + worktrees > 0 {
        let counts = json!({"builds": builds, "closed": closed, "worktrees": worktrees});
        set(&mut out, "servedBy", counts);
    }
    out
}

/// The stage of a build, computed and never kept: closed when retired, draft while it has no
/// one-line command, else ready.
fn build_stage(rec: &Value) -> &'static str {
    if crate::json::truthy(rec, "retiredAt") {
        return "closed";
    }
    let one_line = rec["cmd"]
        .as_str()
        .is_some_and(|cmd| !cmd.trim().is_empty() && !cmd.contains(['\n', '\r']));
    if one_line { "ready" } else { "draft" }
}

/// A launcher as the page sees it: every field present, null or false when unset, with what the
/// launcher is (`joined`, `standalone`) and its usage window.
fn public_launcher(doc: &Value, id: &str, board: &Board) -> Value {
    let mut rec = doc.clone();
    crate::json::default_field(&mut rec, "name", id);
    let usage = usage_of(board, &rec, now_ms());
    let joined = joined_bundle(board, &rec).map_or(Value::Null, Value::String);
    json!({
        "name": rec["name"], "title": nn(doc, "title"), "cmd": nn(doc, "cmd"), "cwd": nn(doc, "cwd"),
        "kind": if doc["kind"].is_null() { json!("app") } else { nn(doc, "kind") },
        "branch": nn(doc, "branch"), "commit": nn(doc, "commit"), "note": nn(doc, "note"),
        "current": doc["current"] == true, "window": doc["window"] == true,
        "bundle": nn(doc, "bundle"), "useEvery": nn(doc, "useEvery"), "keptAt": nn(doc, "keptAt"),
        "keptBy": nn(doc, "keptBy"), "keptUntil": nn(doc, "keptUntil"), "joined": joined,
        "standalone": is_standalone(board, &rec),
        "for": nn(doc, "for"), "master": is_master(board, &display(&rec["name"])),
        "stage": build_stage(&rec), "retiredByItem": nn(doc, "retiredByItem"),
        "useEveryMs": usage.as_ref().map_or(Value::Null, |u| json!(u.every_ms)),
        "lastUsedAt": usage.as_ref().map_or(Value::Null, |u| json!(u.last_used_at)),
        "stale": usage.as_ref().is_some_and(|u| u.stale),
        "retiredAt": nn(doc, "retiredAt"), "retiredBy": nn(doc, "retiredBy"),
        "retireNote": nn(doc, "retireNote"), "createdAt": nn(doc, "createdAt"),
        "createdBy": nn(doc, "createdBy"), "updatedAt": nn(doc, "updatedAt"), "by": nn(doc, "by"),
    })
}

fn public_doc(
    coll: Coll,
    (id, doc): (&str, &Value),
    board: &Board,
    proof_url: &dyn Fn(&Value) -> String,
) -> Value {
    match coll {
        Coll::Items => public_item(doc, id, board, proof_url),
        Coll::Tests => public_test(doc, proof_url),
        Coll::Entries => public_entry(doc, proof_url),
        Coll::Launchers => public_launcher(doc, id, board),
        Coll::Agents => public_agent(doc),
        _ => doc.clone(),
    }
}

/// A run definition as the page sees it: everything but the env values (names stay).
fn public_launch(name: &str, def: &Value) -> Value {
    let env: Map<String, Value> = obj(&def["env"])
        .keys()
        .map(|k| (k.clone(), Value::String(String::new())))
        .collect();
    let mut out = def.clone();
    set(&mut out, "name", name);
    set(&mut out, "env", Value::Object(env));
    out
}

fn board_meta(board: &Board, name: &str) -> Value {
    let counters = if board["counters"].is_null() {
        json!({})
    } else {
        board["counters"].clone()
    };
    let mut meta = json!({
        "project": board["project"],
        "name": name,
        "updatedAt": nn(board, "updatedAt"), "counters": counters,
        "avatar": nn(board, "avatar"),
        "icon": nn(board, "icon"),
        "titleMax": nn(board, "titleMax"),
    });
    if let Some(owner) = crate::portfolio::export_owner(board) {
        set(&mut meta, "owner", owner);
    }
    meta
}

/// A board item as the page sees it: its own fields, with the `name` and `icon` of the card of its key.
fn board_doc(doc: &Value, board: &Board) -> Value {
    let card = &board["cards"][doc["key"].as_str().unwrap_or_default()];
    let mut out = doc.clone();
    set(&mut out, "name", card["name"].clone());
    set(&mut out, "icon", card["icon"].clone());
    out
}

/// Every page document of a board, as sets. The caller diffs them against what it stored (a hash
/// per doc): what is missing from this list is deleted there. `proof_url` is called only for a
/// proof kept on disk (one with a `file`).
#[must_use]
pub fn export_docs(board: &Board, proof_url: &dyn Fn(&Value) -> String) -> Vec<DocChange> {
    let shown = board["name"]
        .as_str()
        .map_or_else(|| display(&board["project"]), str::to_owned);
    docs_of(&BUILT_COLLECTIONS, board, &shown, proof_url)
}

/// The name the board is shown under, read through the home's identity table.
fn shown_at(home: &Path, board: &Board) -> String {
    display_name(
        home,
        &display(&board["project"]),
        board["name"].as_str(),
        None,
    )
}

/// [`export_docs`] with the board's shown name read through the home's identity table.
#[must_use]
pub fn export_docs_at(
    home: &Path,
    board: &Board,
    proof_url: &dyn Fn(&Value) -> String,
) -> Vec<DocChange> {
    docs_of(&BUILT_COLLECTIONS, board, &shown_at(home, board), proof_url)
}

/// The docs of only the collections in `colls`, built exactly as [`export_docs_at`] builds
/// them. The caller keeps what it already has of the other collections.
#[must_use]
pub fn export_colls_at(
    home: &Path,
    board: &Board,
    colls: &[Coll],
    proof_url: &dyn Fn(&Value) -> String,
) -> Vec<DocChange> {
    docs_of(colls, board, &shown_at(home, board), proof_url)
}

fn docs_of(
    colls: &[Coll],
    board: &Board,
    name: &str,
    proof_url: &dyn Fn(&Value) -> String,
) -> Vec<DocChange> {
    let mut docs = Vec::new();
    for coll in colls {
        coll_docs(*coll, board, name, proof_url, &mut docs);
    }
    docs
}

fn coll_docs(
    coll: Coll,
    board: &Board,
    name: &str,
    proof_url: &dyn Fn(&Value) -> String,
    docs: &mut Vec<DocChange>,
) {
    match coll {
        Coll::Meta => {
            docs.push(DocChange::set(Coll::Meta, "board", board_meta(board, name)));
            let kanban = crate::kanban_config::export(board);
            docs.push(DocChange::set(Coll::Meta, "kanban", kanban));
        }
        Coll::Launches => {
            for (launch, def) in section(board, "runDefs") {
                let data = public_launch(launch, def);
                docs.push(DocChange::set(Coll::Launches, launch.clone(), data));
            }
        }
        Coll::Boards => {
            for (id, doc) in section(board, "boards") {
                let data = board_doc(doc, board);
                docs.push(DocChange::set(Coll::Boards, id.clone(), data));
            }
        }
        Coll::Cards | Coll::Deps => {
            for (id, doc) in section(board, coll.as_str()) {
                docs.push(DocChange::set(coll, id.clone(), doc.clone()));
            }
        }
        _ => {
            for (id, doc) in section(board, coll.as_str()) {
                let data = public_doc(coll, (id, doc), board, proof_url);
                docs.push(DocChange::set(coll, id.clone(), data));
            }
        }
    }
}
