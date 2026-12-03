//! Reading a board file and saving it atomically: the temp file and rename of `saveBoard`, the
//! rename retry for Windows sharing errors, and the backup of a board that still needed
//! converting.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use argus_core::clock::file_stamp;
use argus_core::counters::{self, Counter};
use argus_core::fs::{write_atomic_with, write_new};
use serde_json::Value;

use super::damage::read_board_text;
use super::migrate_lead;
use super::normalize::{normalize, stale_schema};
use super::truth::{lookup, off_worker};
use super::{board_dir, board_path};
use crate::Board;
use crate::error::{BoardError, refuse};
use crate::json::{display, section, truthy};

type Unmigrated = HashMap<PathBuf, (String, &'static str)>;

static UNMIGRATED: LazyLock<Mutex<Unmigrated>> = LazyLock::new(Mutex::default);

fn unmigrated() -> std::sync::MutexGuard<'static, Unmigrated> {
    UNMIGRATED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn has_embedded_agents(board: &Board) -> bool {
    section(board, "threads")
        .values()
        .any(|t| t["agents"].as_array().is_some_and(|a| !a.is_empty()))
}

fn note_unmigrated(file: &Path, raw: String, board: &Board) {
    let mut map = unmigrated();
    if stale_schema(board) {
        map.insert(file.to_path_buf(), (raw, "board.v1"));
    } else if has_embedded_agents(board) && !truthy(board, "agentsMigrated") {
        map.insert(file.to_path_buf(), (raw, "board.pre-agents"));
    } else if migrate_lead::pending(board) {
        map.insert(file.to_path_buf(), (raw, "board.pre-lead"));
    } else {
        map.remove(file);
    }
}

/// Read and normalize the board of a project. `None` when it has no board file. A board that
/// still needs converting is remembered, and its first save writes the old text beside it as
/// `board.v1.<timestamp>.json`, `board.pre-agents.<timestamp>.json` or
/// `board.pre-lead.<timestamp>.json`.
///
/// A board that still names a thread `lead` next to its old `coordinator` is refused.
///
/// # Errors
/// The file cannot be read or is not a JSON object.
pub fn read_board(home: &Path, key: &str) -> Result<Option<Board>, BoardError> {
    if let Some(truth) = lookup(home) {
        return Ok(off_worker(|| truth.read(key))?.map(|board| Board::clone(&board)));
    }
    read_board_file(home, key)
}

/// [`read_board`] without a copy when a truth is installed: the truth's own shared board.
///
/// # Errors
/// As [`read_board`].
pub fn read_board_shared(home: &Path, key: &str) -> Result<Option<Arc<Board>>, BoardError> {
    if let Some(truth) = lookup(home) {
        return off_worker(|| truth.read(key));
    }
    Ok(read_board_file(home, key)?.map(Arc::new))
}

/// The board file read and normalized, whatever truth is installed: what a truth imports from
/// and the file code reads.
///
/// # Errors
/// As [`read_board`].
pub fn read_board_file(home: &Path, key: &str) -> Result<Option<Board>, BoardError> {
    let file = board_path(home, key);
    let Some(raw) = read_board_text(&file)? else {
        return Ok(None);
    };
    counters::bump(Counter::BoardFileReads);
    counters::add(Counter::BoardFileBytes, raw.len() as u64);
    let mut board: Value = serde_json::from_str(&raw)?;
    if !board.is_object() {
        return Err(refuse(format!(
            "the board of \"{key}\" is not a JSON object."
        )));
    }
    migrate_lead::check(&board)?;
    note_unmigrated(&file, raw, &board);
    normalize(&mut board);
    Ok(Some(board))
}

fn write_backup(dir: &Path, file: &Path) -> Result<(), BoardError> {
    let Some((raw, name)) = unmigrated().get(file).cloned() else {
        return Ok(());
    };
    let backup = dir.join(format!("{name}.{}.json", file_stamp()));
    write_new(&backup, raw)?;
    unmigrated().remove(file);
    Ok(())
}

/// Save a board with an injectable rename (tests): the unmigrated backup first, then two-space
/// JSON and a newline through `argus_core::fs::write_atomic_with` (temp file, flush to the disk,
/// rename retried on a sharing error).
///
/// # Errors
/// A file cannot be written or the rename keeps failing.
pub fn save_board_with(
    home: &Path,
    board: &Board,
    rename: &dyn Fn(&Path, &Path) -> io::Result<()>,
) -> Result<(), BoardError> {
    let project = display(&board["project"]);
    let dir = board_dir(home, &project);
    fs::create_dir_all(&dir)?;
    let file = board_path(home, &project);
    write_backup(&dir, &file)?;
    let text = format!("{}\n", serde_json::to_string_pretty(board)?);
    write_atomic_with(&file, text.as_bytes(), rename)?;
    Ok(())
}

/// Whether the last read of a board migrated it and the old text is not backed up yet: its
/// first save must happen even when nothing else changed.
pub(super) fn migration_pending(home: &Path, key: &str) -> bool {
    unmigrated().contains_key(&board_path(home, key))
}

/// Save a board atomically.
///
/// # Errors
/// A file cannot be written or the rename keeps failing.
pub fn save_board(home: &Path, board: &Board) -> Result<(), BoardError> {
    save_board_with(home, board, &|from, to| fs::rename(from, to))
}
