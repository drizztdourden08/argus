//! `coord resume check | listeners | report`: the steps of the resume task Argus schedules after an
//! account switch, as plain `coord` commands so the task needs no other shell shape.
//!
//! - `check [--leaving <account key or label>]`: Argus answers, an account is active and it is not
//!   the one being left (default: the account of the current handover cycle); exit 1 when not
//! - `listeners <board> [<thread>]`: the thread (default `lead`) holds a live wake listener; exit
//!   1 when not
//! - `report <board> <thread> resumed|not_resumed`: the verdict on one lead, sent to Argus

use serde_json::{Value, json};

use super::support::link::{connect, take_sub};
use crate::cli::exit::{CoordError, Outcome};
use crate::cli::route::Call;

const REPORT_PATH: &str = "/api/accounts/handover";
const REPORT_USAGE: &str = "coord resume report <board> <thread> resumed|not_resumed";
const LISTENERS_USAGE: &str = "coord resume listeners <board> [<thread>]";
const LEAD_THREAD: &str = "lead";

fn same(account: &Value, wanted: &str) -> bool {
    ["key", "label"].iter().any(|field| {
        account[*field]
            .as_str()
            .is_some_and(|v| v.eq_ignore_ascii_case(wanted))
    })
}

/// The one line of the check: the active account's label, or what is wrong.
fn check_line(accounts: &Value, leaving: Option<&str>) -> Result<String, String> {
    let list = accounts["accounts"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let key = accounts["next"]["from"]
        .as_str()
        .ok_or("not ok: Argus knows no active account.")?;
    let active = list
        .iter()
        .find(|a| a["key"].as_str() == Some(key))
        .ok_or("not ok: the active account is not a known account.")?;
    let label = active["label"]
        .as_str()
        .or(active["key"].as_str())
        .unwrap_or("unnamed");
    match leaving {
        Some(wanted) if same(active, wanted) => Err(format!(
            "not ok: the active account {label} is the account being left."
        )),
        _ => Ok(format!("ok: {label} is the active account.")),
    }
}

fn leaving_of(call: &Call<'_>, cycle: &Value) -> Option<String> {
    let typed = call.options.text("leaving").map(str::to_owned);
    typed.or_else(|| cycle["cycle"]["account"].as_str().map(str::to_owned))
}

fn not_answering(detail: impl std::fmt::Display) -> CoordError {
    CoordError::refuse(format!("not ok: Argus does not answer ({detail})."))
}

fn check(call: &mut Call<'_>) -> Outcome {
    let client = connect(call, false).map_err(not_answering)?;
    client.get("/api/health").map_err(not_answering)?;
    let accounts = client.get("/api/accounts")?;
    let cycle = client.get("/api/accounts/cycle")?;
    let leaving = leaving_of(call, &cycle);
    let line = check_line(&accounts, leaving.as_deref()).map_err(CoordError::refuse)?;
    call.inv.say(&[&line]);
    Ok(())
}

/// Whether `listeners` holds one for `thread` (or the `*` listener of the board).
fn listening(listeners: &Value, thread: &str) -> bool {
    listeners.as_array().is_some_and(|all| {
        all.iter()
            .any(|l| matches!(l["thread"].as_str(), Some(t) if t == thread || t == "*"))
    })
}

fn listeners(call: &mut Call<'_>) -> Outcome {
    let board = call
        .positional
        .first()
        .cloned()
        .ok_or_else(|| CoordError::refuse(format!("usage: {LISTENERS_USAGE}")))?;
    let thread = call
        .positional
        .get(1)
        .map_or(LEAD_THREAD, String::as_str)
        .to_owned();
    let answer = connect(call, false)?.get(&format!("/api/p/{board}/wakes/listeners"))?;
    if !listening(&answer, &thread) {
        return Err(CoordError::refuse(format!(
            "{board}/{thread} has no live wake listener: it did not start."
        )));
    }
    call.inv
        .say(&[&format!("{board}/{thread} has a live wake listener.")]);
    Ok(())
}

fn report_body(args: &[String]) -> Result<Value, String> {
    match args {
        [board, thread, verdict] if matches!(verdict.as_str(), "resumed" | "not_resumed") => {
            Ok(json!({ "action": verdict, "board": board, "thread": thread }))
        }
        _ => Err(format!("usage: {REPORT_USAGE}")),
    }
}

fn report(call: &mut Call<'_>) -> Outcome {
    let body = report_body(&call.positional).map_err(CoordError::refuse)?;
    connect(call, false)?.post(REPORT_PATH, &body)?;
    let word = |key: &str| body[key].as_str().unwrap_or_default().to_owned();
    let line = format!(
        "{}/{}: {}.",
        word("board"),
        word("thread"),
        word("action").replace('_', " ")
    );
    call.inv.say(&[&line]);
    Ok(())
}

/// `coord resume <check|listeners|report>`.
///
/// # Errors
/// A refusal (also when a check fails), or the dashboard's own.
pub fn handle(call: &mut Call<'_>) -> Outcome {
    let sub = take_sub(call);
    match sub.as_deref() {
        Some("check") => check(call),
        Some("listeners") => listeners(call),
        Some("report") => report(call),
        _ => Err(CoordError::refuse(
            "usage: coord resume check | listeners | report (see coord help).",
        )),
    }
}

// test-tag: critical
#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{check_line, listening, report_body};

    fn accounts() -> Value {
        json!({"accounts": [
            {"key": "hotmail", "label": "Hotmail"},
            {"key": "work", "label": "Work"}
        ], "next": {"from": "work"}})
    }

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_check_names_the_active_account_or_what_is_wrong() {
        assert_eq!(
            check_line(&accounts(), Some("hotmail")).unwrap(),
            "ok: Work is the active account."
        );
        assert!(check_line(&accounts(), Some("WORK")).is_err());
        assert!(check_line(&accounts(), Some("Work")).is_err());
        assert!(check_line(&json!({"accounts": []}), None).is_err());
    }

    #[test]
    fn a_listener_counts_for_its_thread_or_the_star() {
        let open = json!([{"thread": "ui"}]);
        assert!(listening(&open, "ui"));
        assert!(!listening(&open, "lead"));
        assert!(listening(&json!([{"thread": "*"}]), "lead"));
        assert!(!listening(&json!([]), "lead"));
    }

    #[test]
    fn a_report_needs_a_board_a_thread_and_a_verdict() {
        assert_eq!(
            report_body(&args(&["rotp", "lead", "not_resumed"])).unwrap(),
            json!({"action": "not_resumed", "board": "rotp", "thread": "lead"})
        );
        assert!(report_body(&args(&["rotp", "lead", "done"])).is_err());
        assert!(report_body(&args(&["rotp"])).is_err());
    }
}
