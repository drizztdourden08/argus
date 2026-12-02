//! The short lists the sub-agent hooks keep on the board: `agentDispatches` (what a lead is
//! about to dispatch), `agentStops` (a stop that came before its start) and `agentLaunches`
//! (an agent id with no record yet). Each keeps its last 20 entries, and an entry ages out.

use argus_board::Board;
use argus_board::json::set;
use argus_core::clock::{now_ms, parse_ms};
use argus_core::js;
use serde_json::Value;

/// A dispatch or a stop note ages out after 10 minutes.
pub const DISPATCH_TTL_MS: i64 = 10 * 60_000;

/// A launch note ages out after an hour.
pub const LAUNCH_TTL_MS: i64 = 60 * 60_000;

const KEEP: usize = 20;

/// The entries of a list that are younger than `ttl`; an entry with no readable `at` is gone.
pub fn recent(list: &Value, ttl: i64) -> Vec<Value> {
    let now = now_ms();
    list.as_array()
        .map(|l| {
            l.iter()
                .filter(|d| {
                    d["at"]
                        .as_str()
                        .and_then(parse_ms)
                        .is_some_and(|at| now - at < ttl)
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// Writes a list to the board, keeping its last 20 entries.
pub fn store(board: &mut Board, key: &str, mut list: Vec<Value>) {
    if list.len() > KEEP {
        list.drain(..list.len() - KEEP);
    }
    set(board, key, Value::Array(list));
}

const HEAD_CHARS: usize = 200;

/// A prompt as it is compared: whitespace collapsed, cut to its first 200 characters.
fn head_of(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").chars().take(HEAD_CHARS).collect()
}

/// The pending dispatch a starting sub-agent is: the same thread, and the one whose prompt
/// head is the sub-agent's own first prompt. Arrival order never decides. When the prompt is
/// not readable yet, a dispatch is taken only when it is the one of its type, or the one left;
/// with several to choose from none is taken, and a dispatch nobody claims ages out. The list
/// is written back, aged.
pub fn take_dispatch(
    board: &mut Board,
    thread: &str,
    kind: &str,
    prompt: Option<&str>,
) -> Option<Value> {
    let mut list = recent(&board["agentDispatches"], DISPATCH_TTL_MS);
    let mine: Vec<usize> = (0..list.len())
        .filter(|&i| list[i]["thread"].as_str() == Some(thread))
        .collect();
    let own_head = prompt.map(head_of).filter(|h| !h.is_empty());
    let same_prompt = |i: &&usize| {
        let stored = list[**i]["promptHead"].as_str().map(head_of);
        match (&stored, &own_head) {
            (Some(s), Some(o)) => !s.is_empty() && (s.starts_with(o) || o.starts_with(s)),
            _ => false,
        }
    };
    let same_type = |i: &&usize| {
        let t = &list[**i]["type"];
        if js::truthy(t) {
            t.as_str() == Some(kind)
        } else {
            kind == "general-purpose"
        }
    };
    let pick = if own_head.is_some() {
        mine.iter().find(same_prompt).copied()
    } else {
        only(mine.iter().filter(same_type)).or_else(|| only(mine.iter()))
    };
    let taken = pick.map(|i| list.remove(i));
    set(board, "agentDispatches", Value::Array(list));
    taken
}

/// The one entry of an iterator; `None` for none or several.
fn only<'a>(mut it: impl Iterator<Item = &'a usize>) -> Option<usize> {
    let first = it.next().copied();
    if it.next().is_some() { None } else { first }
}
