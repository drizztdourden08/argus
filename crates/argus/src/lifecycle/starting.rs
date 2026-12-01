//! A server that was started and has not answered health yet. Its `server.pid` names a live
//! process whose image is argus. During the startup scan the server is slow to answer, so
//! `start`, `status` and the node guard must not take it for "not running" or for the Node server.

use argus_core::Paths;
use argus_core::clock::{now_ms, parse_ms};
use argus_server::instance::{PidRecord, pid_alive, read_pid_file};
use sysinfo::{Pid, ProcessesToUpdate, System};

/// Whether a process image name is argus: `argus`, `argus.exe`, in any case.
#[must_use]
pub fn is_argus_image(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower) == "argus"
}

fn image_name(pid: u32) -> Option<String> {
    let id = Pid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::Some(&[id]), true);
    system
        .process(id)
        .map(|p| p.name().to_string_lossy().into_owned())
}

/// Whether a live process with this id is an argus process.
#[must_use]
pub fn is_argus_process(pid: u32) -> bool {
    pid_alive(pid) && image_name(pid).is_some_and(|n| is_argus_image(&n))
}

/// A booting argus server.
#[derive(Debug, PartialEq, Eq)]
pub struct Starting {
    /// Its process id.
    pub pid: u32,
    /// Whole seconds since it started, 0 when the pid file has no usable start time.
    pub up_seconds: i64,
}

/// The pure decision: a record whose process is argus is a starting server.
#[must_use]
pub fn starting_of(record: Option<&PidRecord>, argus: bool, now: i64) -> Option<Starting> {
    let record = record.filter(|_| argus)?;
    let started = parse_ms(&record.started_at).unwrap_or(now);
    Some(Starting {
        pid: record.pid,
        up_seconds: ((now - started).max(0) + 500) / 1000,
    })
}

/// The argus server of this home that has not answered health yet, if any.
#[must_use]
pub fn starting(paths: &Paths) -> Option<Starting> {
    let record = read_pid_file(&paths.pid_file);
    let argus = record.as_ref().is_some_and(|r| is_argus_process(r.pid));
    starting_of(record.as_ref(), argus, now_ms())
}

/// The line `status` and `start` print for it.
#[must_use]
pub fn line(starting: &Starting) -> String {
    format!(
        "dashboard starting (pid {}, up {} s)",
        starting.pid, starting.up_seconds
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(started_at: &str) -> PidRecord {
        PidRecord {
            pid: 48140,
            port: 47615,
            instance: "i".to_owned(),
            started_at: started_at.to_owned(),
        }
    }

    #[test]
    fn image_names_tell_argus_from_node() {
        assert!(is_argus_image("argus.exe"));
        assert!(is_argus_image("Argus.EXE"));
        assert!(is_argus_image("argus"));
        assert!(!is_argus_image("node.exe"));
        assert!(!is_argus_image("argus-helper.exe"));
    }

    #[test]
    fn an_argus_pid_is_a_starting_server() {
        let started = parse_ms("2026-12-01T10:00:00Z").unwrap();
        let found = starting_of(
            Some(&record("2026-12-01T10:00:00Z")),
            true,
            started + 42_000,
        );
        assert_eq!(
            found,
            Some(Starting {
                pid: 48140,
                up_seconds: 42
            })
        );
    }

    #[test]
    fn a_node_pid_or_no_record_is_not_starting() {
        assert_eq!(starting_of(Some(&record("")), false, 0), None);
        assert_eq!(starting_of(None, true, 0), None);
    }

    #[test]
    fn the_line_names_pid_and_uptime() {
        let s = Starting {
            pid: 7,
            up_seconds: 31,
        };
        assert_eq!(line(&s), "dashboard starting (pid 7, up 31 s)");
    }
}
