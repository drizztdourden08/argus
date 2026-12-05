//! Cargo `target` folders of the known projects and worktrees, seen from Argus.
//!
//! Nothing else prunes them, and one grows to tens of gigabytes. A folder counts only when its place holds a
//! `Cargo.toml` and the folder holds the `CACHEDIR.TAG` cargo writes. A folder changed in the last few minutes is
//! being built in and is left alone. An idle one is deleted whole; one over the size cap loses its incremental
//! folders first, then everything. A delete never follows a link and never leaves the `target` folder.

#![allow(
    clippy::missing_errors_doc,
    clippy::must_use_candidate,
    clippy::module_name_repetitions
)]

mod decide;
mod options;
mod outcome;
mod prune;
mod report;
mod target;
#[cfg(test)]
mod tests;

pub use decide::{Action, Age, action, age};
pub use options::Options;
pub use outcome::{Done, Outcome};
pub use prune::prune;
pub use report::{Info, inspect};
