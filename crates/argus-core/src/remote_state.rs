//! The content of `<COORD_HOME>/remote.json` as `coord remote` reads and writes it:
//! `{ mode, since, by, ciRoots, syncs }`. `ciRoots` maps a project key to its integration checkout
//! and `syncs` to the last full remote sync of a project (`{ at, by, note, today }`); both stay across
//! switches of the mode. A missing or unreadable file means `local` with no roots and no syncs.

use std::io;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::clock::{iso_from_ms, local_offset_seconds, now_iso, now_ms, parse_ms};
use crate::fs::write_atomic;
use crate::remote::switch_file;

/// Nothing calls GitHub.
pub const LOCAL: &str = "local";
/// GitHub is used again.
pub const REMOTE: &str = "remote";

/// The switch as the file holds it; `since` and `by` are `None` while the file is absent.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    /// `local` or `remote`.
    pub mode: String,
    /// When the mode was set (ISO text).
    pub since: Option<String>,
    /// Who set it.
    pub by: Option<String>,
    /// Project key to integration checkout, in the order of the file.
    pub ci_roots: Map<String, Value>,
    /// Project key to the last full remote sync `{ at, by, note, today }`, in the order of the file.
    pub syncs: Map<String, Value>,
}

impl State {
    fn local() -> Self {
        State {
            mode: LOCAL.to_owned(),
            since: None,
            by: None,
            ci_roots: Map::new(),
            syncs: Map::new(),
        }
    }

    fn to_json(&self) -> Value {
        let mut body = json!({ "mode": self.mode, "since": self.since, "by": self.by });
        if !self.ci_roots.is_empty() {
            body["ciRoots"] = Value::Object(self.ci_roots.clone());
        }
        if !self.syncs.is_empty() {
            body["syncs"] = Value::Object(self.syncs.clone());
        }
        body
    }
}

fn object_of(json: &Value, key: &str) -> Map<String, Value> {
    json.get(key)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn text_of(json: &Value, key: &str) -> Option<String> {
    json.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// The state of a coord home: `local` with no roots when the file is absent or unreadable.
#[must_use]
pub fn read_state(coord_home: &Path) -> State {
    let parsed = std::fs::read_to_string(switch_file(coord_home))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    let Some(json) = parsed else {
        return State::local();
    };
    let mode = text_of(&json, "mode").filter(|m| m == LOCAL || m == REMOTE);
    State {
        mode: mode.unwrap_or_else(|| LOCAL.to_owned()),
        since: text_of(&json, "since"),
        by: text_of(&json, "by"),
        ci_roots: object_of(&json, "ciRoots"),
        syncs: object_of(&json, "syncs"),
    }
}

fn save(coord_home: &Path, state: &State) -> io::Result<()> {
    let text = serde_json::to_string_pretty(&state.to_json()).map_err(io::Error::other)?;
    write_atomic(&switch_file(coord_home), format!("{text}\n"))
}

/// Sets the mode (a temp file and a rename); the integration checkouts stay. Returns what was
/// written.
///
/// # Errors
/// The folder or the file cannot be written.
pub fn write_mode(coord_home: &Path, mode: &str, by: Option<&str>) -> io::Result<State> {
    let kept = read_state(coord_home);
    let next = State {
        mode: mode.to_owned(),
        since: Some(now_iso()),
        by: by.map(str::to_owned),
        ci_roots: kept.ci_roots,
        syncs: kept.syncs,
    };
    save(coord_home, &next)?;
    Ok(next)
}

/// Sets, or with `None` clears, the integration checkout of a project; the mode stays.
///
/// # Errors
/// The folder or the file cannot be written.
pub fn set_ci_root(coord_home: &Path, project: &str, dir: Option<&str>) -> io::Result<State> {
    let mut next = read_state(coord_home);
    next.since.get_or_insert_with(now_iso);
    match dir {
        Some(dir) => {
            next.ci_roots.insert(project.to_owned(), json!(dir));
        }
        None => {
            next.ci_roots.shift_remove(project);
        }
    }
    save(coord_home, &next)?;
    Ok(next)
}

/// The longest note a sync record keeps.
const NOTE_MAX: usize = 400;

/// The most full remote syncs a lead makes in a day (owner, 2026-12-02).
pub const SYNCS_PER_DAY: usize = 5;
/// The gap wanted between two syncs, in minutes: a guide, not a hard stop.
pub const SYNC_SPACING_MIN: i64 = 60;

const DAY_MS: i64 = 86_400_000;

/// The local calendar day of an instant, counted from the epoch.
fn local_day(ms: i64, offset_seconds: i32) -> i64 {
    (ms + i64::from(offset_seconds) * 1000).div_euclid(DAY_MS)
}

/// The times of the syncs of a record made on the local day of `now`, oldest first: its `today`
/// list, or its `at` alone for a record written before the list existed.
#[must_use]
pub fn syncs_on(record: &Value, now: i64, offset_seconds: i32) -> Vec<String> {
    let times: Vec<String> = match record.get("today").and_then(Value::as_array) {
        Some(list) => list
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        None => record
            .get("at")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .into_iter()
            .collect(),
    };
    let day = local_day(now, offset_seconds);
    let same_day = |t: &String| parse_ms(t).is_some_and(|ms| local_day(ms, offset_seconds) == day);
    times.into_iter().filter(same_day).collect()
}

/// Records a full remote sync of a project (the mode stays): `{ at, by, note, today }` with the
/// note cut to 400 characters and in `today` the time of every sync of the local day, this one
/// last. Returns the record.
///
/// # Errors
/// The folder or the file cannot be written.
pub fn record_sync(
    coord_home: &Path,
    project: &str,
    by: Option<&str>,
    note: &str,
) -> io::Result<Value> {
    let mut next = read_state(coord_home);
    let now = now_ms();
    let at = iso_from_ms(now);
    next.since.get_or_insert_with(|| at.clone());
    let note: String = note.chars().take(NOTE_MAX).collect();
    let mut today = next
        .syncs
        .get(project)
        .map(|record| syncs_on(record, now, local_offset_seconds()))
        .unwrap_or_default();
    today.push(at.clone());
    let record = json!({ "at": at, "by": by, "note": note, "today": today });
    next.syncs.insert(project.to_owned(), record.clone());
    save(coord_home, &next)?;
    Ok(record)
}
