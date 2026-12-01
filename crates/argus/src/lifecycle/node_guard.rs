//! `argus serve` never opens a dashboard home that the Node dashboard is using: both would write
//! the same database and the same `server.pid`. The Node server records itself in that pid file
//! like argus does, so the guard reads it: a live process there that does not answer and whose image
//! is not argus is the Node dashboard (or at least not ours), and a port that answers health without the argus
//! `impl` field is the Node dashboard for certain.

use argus_core::Paths;
use argus_core::config::peek_config;
use argus_server::instance::{pid_alive, probe, read_pid_file};
use serde_json::Value;

use super::starting::is_argus_process;

/// Whether the pid file belongs to the Node dashboard: a health answer without `impl: argus`, or
/// no answer from a live process that is not argus (an argus still booting does not answer yet).
fn is_node(health: Option<&Value>, alive: bool, argus_process: bool) -> bool {
    match health {
        Some(h) => h["impl"] != "argus",
        None => alive && !argus_process,
    }
}

/// The refusal for `argus serve`, or `None` when the home is free of a Node server.
pub async fn refusal(paths: &Paths) -> Option<String> {
    let record = read_pid_file(&paths.pid_file)?;
    let config = peek_config(paths, None);
    let token = config
        .as_ref()
        .filter(|c| c["requireToken"] == true)
        .and_then(|c| c["token"].as_str().map(str::to_owned));
    let health = match record.port {
        0 => None,
        port => probe(port, token.as_deref()).await,
    };
    let alive = pid_alive(record.pid);
    let argus = alive && is_argus_process(record.pid);
    is_node(health.as_ref(), alive, argus).then(|| {
        format!(
            "the Node dashboard seems to be using {} (pid {}, port {}) and `argus serve` would \
             write the same database. Give argus its own folder with --data-dir <folder>, or stop \
             the Node dashboard first. (If pid {} is not the dashboard, delete {}.)",
            paths.home.display(),
            record.pid,
            record.port,
            record.pid,
            paths.pid_file.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_health_answer_decides_first() {
        assert!(!is_node(Some(&json!({"impl": "argus"})), true, false));
        assert!(is_node(Some(&json!({"ok": true})), true, true));
    }

    #[test]
    fn a_silent_live_node_process_is_the_node_dashboard() {
        assert!(is_node(None, true, false));
    }

    #[test]
    fn a_silent_argus_process_is_not_the_node_dashboard() {
        assert!(!is_node(None, true, true));
    }

    #[test]
    fn a_dead_pid_is_not_the_node_dashboard() {
        assert!(!is_node(None, false, false));
    }
}
