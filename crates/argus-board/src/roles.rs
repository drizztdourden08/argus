//! The two special boards, found by their role and never by their key: the Overlord's board
//! (once the key `portfolio`) and the Argus app's own board (once `argus`). The identity table
//! (`argus_core::boards`) is the truth when `boards.json` exists. A home without the table (test
//! homes, a home before the migration) names its boards by folder, so the old keys stand for the
//! roles there and nowhere else.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::SystemTime;

use argus_core::boards::{self, BoardId, Role};

const TABLE: &str = "boards.json";
const LEGACY_OVERLORD: &str = "portfolio";
const LEGACY_ARGUS: &str = "argus";

fn legacy_key(role: Role) -> &'static str {
    if role == Role::Overlord {
        LEGACY_OVERLORD
    } else {
        LEGACY_ARGUS
    }
}

/// Does the home carry an identity table?
#[must_use]
pub fn table_present(home: &Path) -> bool {
    home.join(TABLE).is_file()
}

/// The id a key, alias or id names in the table; `None` without a table or when unknown.
#[must_use]
pub fn table_id(home: &Path, s: &str) -> Option<BoardId> {
    table_present(home)
        .then(|| boards::resolve(home, s))
        .flatten()
}

/// What says the table changed: its file time and size.
type Stamp = (SystemTime, u64);

/// The id each role had when the table last had a given stamp, by home and role.
type Held = HashMap<(PathBuf, &'static str), (Stamp, Option<String>)>;

static HELD: LazyLock<Mutex<Held>> = LazyLock::new(Mutex::default);

/// Whether a board held a role when the table last had a given stamp, by home, board and role.
type Answers = HashMap<(PathBuf, String, &'static str), (Stamp, bool)>;

/// Answers kept before the map starts over: boards asked about are few, an odd id must not grow it.
const ANSWERS_KEPT: usize = 512;

static ANSWERED: LazyLock<Mutex<Answers>> = LazyLock::new(Mutex::default);

fn table_stamp(home: &Path) -> Option<Stamp> {
    let meta = fs::metadata(home.join(TABLE)).ok()?;
    meta.is_file().then_some(())?;
    Some((meta.modified().ok()?, meta.len()))
}

/// The id of a role from the table, read again only when the table file changed.
fn id_in_table(home: &Path, role: Role, stamp: Stamp) -> Option<String> {
    let key = (home.to_path_buf(), legacy_key(role));
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, id)) = held.get(&key)
        && *at == stamp
    {
        return id.clone();
    }
    let id = boards::by_role(home, role);
    held.insert(key, (stamp, id.clone()));
    id
}

/// The id of the board that holds `role`: from the table, else (no table) the legacy folder. The
/// table is parsed again only when its file time or size moved.
#[must_use]
pub fn id_of(home: &Path, role: Role) -> Option<String> {
    if let Some(stamp) = table_stamp(home) {
        return id_in_table(home, role, stamp);
    }
    let key = legacy_key(role);
    home.join(key)
        .join("board.json")
        .is_file()
        .then(|| key.to_owned())
}

/// Does the board `id` (an id or an alias) hold `role`?
#[must_use]
pub fn is_role(home: &Path, id: &str, role: Role) -> bool {
    if let Some(stamp) = table_stamp(home) {
        return role_in_table(home, id, role, stamp);
    }
    id == legacy_key(role)
}

/// The answer from the table, read again only when the table file changed.
fn role_in_table(home: &Path, id: &str, role: Role, stamp: Stamp) -> bool {
    let key = (home.to_path_buf(), id.to_owned(), legacy_key(role));
    let mut held = ANSWERED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, answer)) = held.get(&key)
        && *at == stamp
    {
        return *answer;
    }
    let answer = table_id(home, id).is_some_and(|b| boards::role(home, &b) == Some(role));
    if held.len() >= ANSWERS_KEPT {
        held.clear();
    }
    held.insert(key, (stamp, answer));
    answer
}

/// Is this the Overlord's board?
#[must_use]
pub fn is_overlord(home: &Path, id: &str) -> bool {
    is_role(home, id, Role::Overlord)
}

/// Is this the Argus app's own board?
#[must_use]
pub fn is_argus(home: &Path, id: &str) -> bool {
    is_role(home, id, Role::Argus)
}

/// The key of the Overlord's board: the id of the board that holds the role, else (no such board
/// yet) its old key `portfolio`. Wakes, listeners and boards are keyed by this, never by an alias.
#[must_use]
pub fn overlord_key(home: &Path) -> String {
    id_of(home, Role::Overlord).unwrap_or_else(|| LEGACY_OVERLORD.to_owned())
}

#[cfg(test)]
mod overlord_key_tests {
    use super::*;

    #[test]
    fn an_empty_home_gives_the_legacy_key() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(overlord_key(dir.path()), "portfolio");
    }

    #[test]
    fn a_changed_table_is_read_again_and_an_unchanged_one_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let table = |id: &str| {
            format!(
                r#"{{"version":1,"state":"active","boards":{{"{id}":
                {{"name":"Overlord","aliases":[],"role":"overlord"}}}}}}"#
            )
        };
        std::fs::write(dir.path().join("boards.json"), table("bja1s18")).unwrap();
        assert_eq!(overlord_key(dir.path()), "bja1s18");
        assert_eq!(overlord_key(dir.path()), "bja1s18");
        std::fs::write(dir.path().join("boards.json"), table("bk2m9x3q")).unwrap();
        assert_eq!(overlord_key(dir.path()), "bk2m9x3q");
    }

    #[test]
    fn a_role_answer_follows_the_table_when_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let table = |id: &str| {
            format!(
                r#"{{"version":1,"state":"active","boards":{{"{id}":
                {{"name":"Overlord","aliases":["portfolio"],"role":"overlord"}}}}}}"#
            )
        };
        std::fs::write(dir.path().join("boards.json"), table("bja1s18")).unwrap();
        assert!(is_overlord(dir.path(), "bja1s18"));
        assert!(is_overlord(dir.path(), "portfolio"));
        assert!(!is_argus(dir.path(), "bja1s18"));
        std::fs::write(dir.path().join("boards.json"), table("bk2m9x3q0")).unwrap();
        assert!(!is_overlord(dir.path(), "bja1s18"));
        assert!(is_overlord(dir.path(), "bk2m9x3q0"));
    }

    #[test]
    fn a_table_with_an_overlord_gives_its_id() {
        let dir = tempfile::tempdir().unwrap();
        let table = r#"{"version":1,"state":"active","boards":{"bja1s18":
            {"name":"Overlord","aliases":["portfolio"],"role":"overlord"}}}"#;
        std::fs::write(dir.path().join("boards.json"), table).unwrap();
        assert_eq!(overlord_key(dir.path()), "bja1s18");
    }
}
