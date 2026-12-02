//! The typed change of one board export: which docs moved and the boards on both sides.

use std::sync::Arc;

use argus_board::Board;
use argus_core::Coll;

/// What one export of a board changed in the store. It is only ever sent when something did.
#[derive(Debug, Clone)]
pub struct BoardDelta {
    /// The project key, or `_portfolio`.
    pub key: String,
    /// The seq of the last change the export wrote.
    pub seq: i64,
    /// Docs that were set.
    pub changed: Vec<(Coll, String)>,
    /// Docs that were deleted.
    pub removed: Vec<(Coll, String)>,
    /// The board after the export.
    pub board: Arc<Board>,
    /// The board the previous export left, when there was one.
    pub before: Option<Arc<Board>>,
}
