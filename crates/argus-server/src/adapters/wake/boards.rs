//! The boards as the wake logic reads them: [`BoardView`]s parsed once per export and kept, so
//! the many reads of a registry pass cost no parse. Also what the wake logic asks the live view
//! of sub-agents.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::SystemTime;

use argus_agents::AgentWatcher;
use argus_board::Board;
use argus_board::agent_archive::AgentArchive;
use argus_core::ids::PORTFOLIO;
use argus_wake::board::BoardView;
use argus_wake::source::{AgentLive, BoardSource};

use crate::boards::BoardReader;

/// The project boards, as [`BoardView`]s.
pub struct WakeBoards {
    overlord: String,
    reader: BoardReader,
    kept: RwLock<HashMap<String, Arc<BoardView>>>,
    portfolio: Mutex<Option<(PortfolioStamp, Arc<BoardView>)>>,
}

/// When the portfolio file last changed, and the truth's commit count of it.
type PortfolioStamp = (SystemTime, Option<u64>);

/// A board as the wake logic sees it. The view shares the board it is given, so the board is
/// not copied.
#[must_use]
pub fn view_of(board: &Arc<Board>) -> Arc<BoardView> {
    view_with(board, Arc::default())
}

/// [`view_of`] for a board that left its old ended agents in an archive.
#[must_use]
pub fn view_with(board: &Arc<Board>, archive: Arc<AgentArchive>) -> Arc<BoardView> {
    Arc::new(BoardView::from_shared_with(Arc::clone(board), archive))
}

impl WakeBoards {
    /// Boards read through `reader`, with a kept copy per key; `overlord` is the id of the Overlord's board.
    #[must_use]
    pub fn new(reader: BoardReader, overlord: String) -> Self {
        WakeBoards {
            overlord,
            reader,
            kept: RwLock::new(HashMap::new()),
            portfolio: Mutex::new(None),
        }
    }

    /// The portfolio board, parsed again only when its file changed or the board truth
    /// committed it (the file lags those commits until their flush).
    fn portfolio_view(&self) -> Option<Arc<BoardView>> {
        let stamp = self
            .reader
            .modified(PORTFOLIO)
            .map(|at| (at, self.reader.commits(PORTFOLIO)));
        let mut held = self
            .portfolio
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let (Some(stamp), Some((at, view))) = (stamp, held.as_ref())
            && stamp == *at
        {
            return Some(Arc::clone(view));
        }
        let view = view_of(&self.reader.fresh(PORTFOLIO)?);
        *held = stamp.map(|at| (at, Arc::clone(&view)));
        Some(view)
    }

    fn keep(&self, key: &str, board: &Arc<Board>) {
        self.kept
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_owned(), view_with(board, self.reader.archive(key)));
    }
}

impl BoardSource for WakeBoards {
    fn adopt(&self, scope: &str, board: &Arc<Board>) {
        self.keep(scope, board);
    }

    /// Reads the board of a key again, as just exported.
    fn refresh(&self, scope: &str) {
        if let Some(board) = self.reader.board(scope) {
            self.keep(scope, &board);
        }
    }

    fn overlord(&self) -> String {
        self.overlord.clone()
    }

    fn scopes(&self) -> Vec<String> {
        self.reader
            .projects()
            .into_iter()
            .map(|p| p.key)
            .filter(|key| self.board(key).is_some())
            .collect()
    }

    /// The portfolio board holds the dependency ledger. The delta listeners hear no export of
    /// it, so its file time is looked at on each read and the copy is parsed again only when it moved.
    fn board(&self, scope: &str) -> Option<Arc<BoardView>> {
        if scope == PORTFOLIO {
            return self.portfolio_view();
        }
        let kept = self.kept.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(view) = kept.get(scope) {
            return Some(Arc::clone(view));
        }
        drop(kept);
        let (board, archive) = self.reader.board_with_archive(scope)?;
        let view = view_with(&board, archive);
        self.kept
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(scope.to_owned(), Arc::clone(&view));
        Some(view)
    }
}

/// The live view of sub-agents, when there is one.
pub struct WatcherLive {
    watcher: Option<Arc<AgentWatcher>>,
}

impl WatcherLive {
    /// Asks `watcher` (nothing, when it is off).
    #[must_use]
    pub fn new(watcher: Option<Arc<AgentWatcher>>) -> Self {
        WatcherLive { watcher }
    }
}

impl AgentLive for WatcherLive {
    fn last_activity_at(&self, scope: &str, agent: &str) -> Option<String> {
        self.watcher.as_ref()?.live(scope, agent)?.last_activity_at
    }
}
