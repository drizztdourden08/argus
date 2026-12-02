//! The board truth tables: a board split into field rows and doc rows (one per member of each
//! top-level object field), a pure diff of two boards, a pure 3-way merge, and the SQL that
//! loads and commits them. Rebuilding the rows gives the same JSON, key for key and in order.

mod diff;
mod merge;
mod rows;
mod sql;
mod state;

pub use diff::{RowDiff, diff_boards, diff_rows};
pub use merge::{Merged, merge};
pub use rows::{DocRow as BoardDoc, FieldKind, FieldRow, Rows, join, split};
pub use sql::{commit, load};
pub use state::{BoardState, mark_exported, read_state};
