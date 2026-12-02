//! Reading boards for the services: the sync service's last good copy, else the file on disk.

use argus_core::lead::LEAD_ROLE;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use argus_board::Board;
use argus_board::agent_archive::AgentArchive;
use argus_board::deps::BoardSource;
use argus_board::error::BoardError;
use argus_board::roles;
use argus_board::store::truth::lookup;
use argus_board::store::{board_path, read_board};
use argus_core::boards::Role;
use argus_sync::{ProjectRow, SyncService};

const ENDED: [&str; 2] = ["done", "archived"];

/// What the services read of the boards.
#[derive(Clone)]
pub struct BoardReader {
    sync: Option<Arc<SyncService>>,
    coord_home: PathBuf,
}

impl BoardReader {
    /// A reader over the sync service, falling back to the boards under `coord_home`.
    #[must_use]
    pub fn new(sync: Option<Arc<SyncService>>, coord_home: PathBuf) -> Self {
        BoardReader { sync, coord_home }
    }

    /// The board of a key, when there is one that reads: the sync service's shared copy (a
    /// pointer copy, no deep clone), else the file read once.
    #[must_use]
    pub fn board(&self, key: &str) -> Option<Arc<Board>> {
        let kept = self.sync.as_ref().and_then(|s| s.board(key));
        kept.or_else(|| {
            read_board(&self.coord_home, key)
                .ok()
                .flatten()
                .map(Arc::new)
        })
    }

    /// The board of a key with the archive of its old ended agents, as one pair. A board read
    /// from its file holds every agent and has an empty archive. A reader of ended agents reads
    /// the board's agents and then the archive's.
    #[must_use]
    pub fn board_with_archive(&self, key: &str) -> Option<(Arc<Board>, Arc<AgentArchive>)> {
        let kept = self.sync.as_ref().and_then(|s| s.kept(key));
        kept.or_else(|| self.board(key).map(|board| (board, Arc::default())))
    }

    /// The archive of a key's old ended agents; empty for a board the sync service does not hold.
    #[must_use]
    pub fn archive(&self, key: &str) -> Arc<AgentArchive> {
        let kept = self.sync.as_ref().and_then(|s| s.kept(key));
        kept.map_or_else(Arc::default, |(_, archive)| archive)
    }

    /// The board file of a key as it is on disk now, else the last good copy. For a board that
    /// another writer changed a moment ago and the sync service has not exported yet.
    #[must_use]
    pub fn fresh(&self, key: &str) -> Option<Arc<Board>> {
        read_board(&self.coord_home, key)
            .ok()
            .flatten()
            .map(Arc::new)
            .or_else(|| self.sync.as_ref().and_then(|s| s.board(key)))
    }

    /// When the board file of a key last changed, when there is one.
    #[must_use]
    pub fn modified(&self, key: &str) -> Option<SystemTime> {
        let file = board_path(&self.coord_home, key);
        std::fs::metadata(file).and_then(|m| m.modified()).ok()
    }

    /// The commit count of a key while the board truth runs. The file lags the truth's
    /// commits, so a copy kept by file time alone would miss a commit until its flush.
    #[must_use]
    pub fn commits(&self, key: &str) -> Option<u64> {
        lookup(&self.coord_home).and_then(|truth| truth.seq(key))
    }

    /// The projects the sync service knows; none without it.
    #[must_use]
    pub fn projects(&self) -> Vec<ProjectRow> {
        self.sync.as_ref().map(|s| s.projects()).unwrap_or_default()
    }

    /// The id of the Overlord's board, found by its role.
    #[must_use]
    pub fn overlord(&self) -> Option<String> {
        roles::id_of(&self.coord_home, Role::Overlord)
    }

    /// The Overlord's board.
    #[must_use]
    pub fn overlord_board(&self) -> Option<Arc<Board>> {
        self.board(&self.overlord()?)
    }

    /// Is this board (an id or an alias) the Overlord's?
    #[must_use]
    pub fn is_overlord(&self, id: &str) -> bool {
        roles::is_overlord(&self.coord_home, id)
    }

    /// The live lead thread of the Overlord's board.
    #[must_use]
    pub fn overlord_thread(&self) -> Option<String> {
        self.lead(&self.overlord()?)
    }

    /// The thread of a board that coordinates it, unless it is done or archived.
    #[must_use]
    pub fn lead(&self, key: &str) -> Option<String> {
        let board = self.board(key)?;
        lead_in(&board)
    }
}

/// The boards the dependency calls decide from: the sync service's shared copy, else the file.
/// A file that cannot be read is an error, never a missing board, so a reconcile does not take a
/// damaged board for a gone one.
pub struct CachedBoards(pub BoardReader);

impl BoardSource for CachedBoards {
    fn board(&self, key: &str) -> Result<Option<Arc<Board>>, BoardError> {
        let kept = self.0.sync.as_ref().and_then(|s| s.board(key));
        if kept.is_some() {
            return Ok(kept);
        }
        Ok(read_board(&self.0.coord_home, key)?.map(Arc::new))
    }
}

/// The id of the first thread of a board whose role is `lead` and whose status is not
/// `done` or `archived`.
#[must_use]
pub fn lead_in(board: &Board) -> Option<String> {
    let threads = board["threads"].as_object()?;
    threads
        .values()
        .find(|t| t["role"] == LEAD_ROLE && !ENDED.contains(&t["status"].as_str().unwrap_or("")))
        .and_then(|t| t["id"].as_str().map(str::to_owned))
}
