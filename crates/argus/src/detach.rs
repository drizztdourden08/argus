//! Processes the tray and the MCP bridge start: hidden, without a console, not waited for.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

use argus_core::process::{CREATE_NO_WINDOW, hidden_command, run_dir};

const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

fn quiet(program: impl AsRef<OsStr>, args: &[&OsStr], flags: u32) -> Command {
    let mut command = hidden_command(program);
    command
        .args(args)
        .creation_flags(flags)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// `argus <args>` in the folder of the binary, not the caller's.
fn own(exe: &Path, args: &[&OsStr], flags: u32) -> Command {
    let mut command = quiet(exe, args, flags);
    command.current_dir(run_dir(exe));
    command
}

/// Starts `argus <args>` apart from this process: it outlives the tray and the job it runs in.
/// A job that does not allow breakaway gets the process without it.
///
/// # Errors
///
/// The program could not be started.
pub fn argus(args: &[OsString]) -> io::Result<()> {
    argus_native::keep_stdio_private();
    let exe = std::env::current_exe()?;
    let args: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
    let flags = DETACHED_PROCESS | CREATE_NO_WINDOW;
    own(&exe, &args, flags | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
        .or_else(|_| own(&exe, &args, flags).spawn())
        .map(drop)
}

/// Starts a program that shows its own window (the folder of the logs) and does not wait.
///
/// # Errors
///
/// The program could not be started.
pub fn windowed(program: &str, args: &[&OsStr]) -> io::Result<()> {
    quiet(program, args, 0).spawn().map(drop)
}

/// Ends the process `pid` and its children.
pub fn kill(pid: u32) {
    let pid = pid.to_string();
    let args = ["/PID", &pid, "/T", "/F"].map(OsStr::new);
    let _ended = hidden_command("taskkill")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

// test-tag: critical
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tray_starts_in_the_folder_of_the_binary() {
        let exe = Path::new("C:/apps/argus/argus.exe");
        let command = own(exe, &[], CREATE_NO_WINDOW);
        assert_eq!(command.get_current_dir(), Some(Path::new("C:/apps/argus")));
    }
}
