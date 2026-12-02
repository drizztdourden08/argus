//! Reading a board file for an export: no lock (saves are renames); a busy file or a half
//! written one is retried a few times. An export read can name the board it last parsed and the
//! stamp of that text: when the file still holds the same text, that board is handed back and
//! the text is not parsed again.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use argus_board::store::{BoardDamage, board_path, normalize, read_board_text};
use argus_board::{Board, BoardError};
use argus_core::counters::{self, Counter};

const ATTEMPTS: u32 = 4;
const PAUSE: Duration = Duration::from_millis(40);

/// The length and a 64-bit hash of a board file's text. Two reads with the same stamp read the
/// same text, so they parse to the same board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    len: usize,
    hash: u64,
}

impl Stamp {
    fn of(text: &str) -> Self {
        let mut h = DefaultHasher::new();
        text.hash(&mut h);
        Stamp {
            len: text.len(),
            hash: h.finish(),
        }
    }
}

/// A board an export read: the stamp of its text, none when the board has to be parsed again on
/// every read, and the board.
pub(crate) type Stamped = (Option<Stamp>, Arc<Board>);

/// Whether normalizing the board reads the clock: a board before schema 2 is stamped as it
/// migrates, and an agent still embedded in a thread may be given the time now. Such a board is
/// parsed again on every read, as before.
fn reads_clock(raw: &Board) -> bool {
    let current = raw["kind"] == "portfolio" || raw["schema"].as_f64().is_some_and(|s| s >= 2.0);
    let embedded = raw["threads"]
        .as_object()
        .is_some_and(|t| t.values().any(|t| t.get("agents").is_some()));
    !current || embedded
}

fn read_text(home: &Path, key: &str) -> Result<Option<String>, BoardError> {
    let text = read_board_text(&board_path(home, key))?;
    if text.is_some() {
        counters::bump(Counter::ExporterReads);
    }
    Ok(text)
}

/// The board of a text, normalized, and whether normalizing it read the clock.
fn parse(text: &str) -> Result<(Board, bool), BoardError> {
    counters::add(Counter::ExportBytesParsed, text.len() as u64);
    let mut board: Board = serde_json::from_str(text)?;
    let clock = reads_clock(&board);
    normalize(&mut board);
    Ok((board, clock))
}

fn read_once(home: &Path, key: &str) -> Result<Option<Board>, BoardError> {
    let Some(text) = read_text(home, key)? else {
        return Ok(None);
    };
    Ok(Some(parse(&text)?.0))
}

fn read_known_once(
    home: &Path,
    key: &str,
    known: Option<&(Stamp, Arc<Board>)>,
) -> Result<Option<Stamped>, BoardError> {
    let Some(text) = read_text(home, key)? else {
        return Ok(None);
    };
    let stamp = Stamp::of(&text);
    if let Some((_, board)) = known.filter(|(at, _)| *at == stamp) {
        counters::bump(Counter::ExportsUnparsed);
        return Ok(Some((Some(stamp), Arc::clone(board))));
    }
    let (board, clock) = parse(&text)?;
    Ok(Some(((!clock).then_some(stamp), Arc::new(board))))
}

fn retryable(e: &BoardError) -> bool {
    match e {
        BoardError::Io(io) => {
            matches!(
                io.kind(),
                ErrorKind::PermissionDenied | ErrorKind::ResourceBusy
            ) || io.raw_os_error() == Some(32)
        }
        BoardError::Json(_) => true,
        BoardError::Damaged { damage, .. } => matches!(damage, BoardDamage::NotJson(_)),
        _ => false,
    }
}

async fn retried<T>(mut once: impl FnMut() -> Result<T, BoardError>) -> Result<T, BoardError> {
    let mut attempt = 1;
    loop {
        match once() {
            Err(e) if retryable(&e) && attempt < ATTEMPTS => {
                attempt += 1;
                tokio::time::sleep(PAUSE).await;
            }
            other => return other,
        }
    }
}

/// The board parsed and normalized; `None` when there is none.
///
/// # Errors
/// The file stayed unreadable or invalid after the retries.
pub async fn read_board_file(home: &Path, key: &str) -> Result<Option<Board>, BoardError> {
    retried(|| read_once(home, key)).await
}

/// The board for an export, with the stamp of its text. When the file holds the text `known`
/// was parsed from, that board is handed back unparsed; `None` when there is no board.
///
/// # Errors
/// The file stayed unreadable or invalid after the retries.
pub(crate) async fn read_board_known(
    home: &Path,
    key: &str,
    known: Option<&(Stamp, Arc<Board>)>,
) -> Result<Option<Stamped>, BoardError> {
    retried(|| read_known_once(home, key, known)).await
}
