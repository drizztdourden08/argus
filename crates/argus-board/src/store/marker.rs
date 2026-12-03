//! What a board lock file may say. Today a lock is empty and the 15 s rule applies. A server
//! that owns the truth writes `argus-server <pid> <boot>`: while that pid lives the lock is
//! never stale, and once it is dead the CLI refuses to break it, because the server holds
//! changes the file does not have yet.

use std::fs;
use std::path::Path;

use sysinfo::{Pid, ProcessesToUpdate, System};

const MARK: &str = "argus-server";

/// How a lock file's content classifies the lock.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Owner {
    /// No server mark: the age rule decides.
    Plain,
    /// A server mark with this pid.
    Server(u32),
}

fn parse(text: &str) -> Owner {
    let mut words = text.split_whitespace();
    if words.next() != Some(MARK) {
        return Owner::Plain;
    }
    words
        .next()
        .and_then(|pid| pid.parse::<u32>().ok())
        .map_or(Owner::Plain, Owner::Server)
}

/// Who wrote this lock file; an unreadable file counts as plain.
pub(super) fn owner_of(path: &Path) -> Owner {
    fs::read_to_string(path).map_or(Owner::Plain, |text| parse(&text))
}

/// True while a process with this pid exists.
pub(super) fn pid_alive(pid: u32) -> bool {
    let target = Pid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::Some(&[target]), true);
    system.process(target).is_some()
}

/// Whether a lock that says `text` was left by a server that is gone, so a server starting with
/// the mark `ours` may clear it: a mark of another pid that is dead, or of our own pid with
/// another boot stamp (an earlier server whose pid we reuse). Our own mark, a live server's
/// and a plain lock are kept.
#[must_use]
pub fn stale_server_mark(text: &str, ours: &str) -> bool {
    if text.trim() == ours.trim() {
        return false;
    }
    match parse(text) {
        Owner::Plain => false,
        Owner::Server(pid) => pid == std::process::id() || !pid_alive(pid),
    }
}
