//! The board a refresh exports: the truth's copy while the truth owns the boards of the home
//! (`board.json` lags its commits by design, so the file can hold an older board), else the
//! file.

use std::sync::Arc;

use argus_board::store::truth::BoardTruth;
use argus_board::{Board, BoardError};

use crate::read::{Stamp, Stamped, read_board_file, read_board_known};
use crate::state::State;

impl State {
    /// The truth's copy of `key`, read on a blocking thread; `None` when no truth runs.
    async fn truth_copy(&self, key: &str) -> Option<Result<Option<Arc<Board>>, BoardError>> {
        let truth = self.truth()?;
        let key = key.to_owned();
        match tokio::task::spawn_blocking(move || truth.read(&key)).await {
            Ok(read) => Some(read),
            Err(e) => Some(Err(std::io::Error::other(e).into())),
        }
    }

    /// Before a resync, the truth takes in a file written behind it (a hand edit), so the
    /// resync exports what the file says. Nothing without a truth; a failure is logged and the
    /// resync goes on with the truth's copy.
    pub(crate) async fn import_for_resync(&self, key: &str) {
        let Some(truth) = self.truth() else {
            return;
        };
        let owned = key.to_owned();
        let done = tokio::task::spawn_blocking(move || truth.import_file(&owned)).await;
        if let Ok(Err(e)) = done {
            self.warn("board import failed", key, &e);
        }
    }

    /// The board of `key` as it is now; `None` when there is none.
    pub(crate) async fn read_current(&self, key: &str) -> Result<Option<Board>, BoardError> {
        match self.truth_copy(key).await {
            Some(read) => read.map(|board| board.map(Arc::unwrap_or_clone)),
            None => read_board_file(self.coord_home(), key).await,
        }
    }

    /// [`Self::read_current`] for an export, with the stamp of the file text when it came from
    /// the file. The truth's copy has no file text, so it carries no stamp.
    pub(crate) async fn read_current_known(
        &self,
        key: &str,
        known: Option<&(Stamp, Arc<Board>)>,
    ) -> Result<Option<Stamped>, BoardError> {
        match self.truth_copy(key).await {
            Some(read) => read.map(|board| board.map(|board| (None, board))),
            None => read_board_known(self.coord_home(), key, known).await,
        }
    }
}
