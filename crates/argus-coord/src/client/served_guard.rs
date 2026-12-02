//! The deadlock guard of served verbs: while a thread is inside a truth commit, a nested `coord`
//! call on that thread must not ask the server (which would wait for the commit it is in).

use std::cell::Cell;

thread_local! {
    static IN_COMMIT: Cell<bool> = const { Cell::new(false) };
}

/// Marks this thread as inside a truth commit (`true`) or out of it (`false`).
pub fn set_in_truth_commit(inside: bool) {
    IN_COMMIT.with(|flag| flag.set(inside));
}

/// Whether this thread is inside a truth commit.
#[must_use]
pub fn in_truth_commit() -> bool {
    IN_COMMIT.with(Cell::get)
}
