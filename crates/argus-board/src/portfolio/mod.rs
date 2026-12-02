//! The portfolio (shown as Argus, the overview of every project): one level above every project
//! board. Its store is `<home>/_portfolio/board.json`, board-shaped so locking is shared. It
//! keeps the registry of projects and the entries the owner posted on the Argus page; the
//! project cards are computed from every project's board.

mod boards;
mod cards;
mod deliver;
mod owner_items;
mod profile;
mod registry;

pub use boards::{apply_owner_op, needs_reconcile, reconcile};
pub use cards::{summarize, summarize_held};
pub use deliver::{PortfolioImport, dispatch_entry, import_portfolio_entries};
pub(crate) use profile::export_owner;
pub use registry::{project_keys, shape};
