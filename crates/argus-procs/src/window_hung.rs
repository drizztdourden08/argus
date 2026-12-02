//! The hung flag of the visible top-level windows of some processes, read through the window
//! manager. A process with no visible top-level window is left out of the answer, which the
//! sampler reads as responding.
#![cfg_attr(windows, allow(unsafe_code))]

use std::collections::HashMap;

/// Off Windows nothing has windows, so every process responds.
#[cfg(not(windows))]
pub fn responding(_pids: &[u32]) -> Result<HashMap<u32, bool>, String> {
    Ok(HashMap::new())
}

/// `pid` to false when any visible top-level window of it is hung, true otherwise.
#[cfg(windows)]
pub fn responding(pids: &[u32]) -> Result<HashMap<u32, bool>, String> {
    use std::collections::HashSet;
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::WindowsAndMessaging::EnumWindows;

    let mut scan = Scan {
        wanted: pids.iter().copied().collect::<HashSet<_>>(),
        found: HashMap::new(),
    };
    let arg = LPARAM(std::ptr::from_mut(&mut scan) as isize);
    // SAFETY: `visit` only reads `arg` as the `Scan` above, which outlives the call; EnumWindows
    // runs the callback on this thread before it returns.
    unsafe { EnumWindows(Some(visit), arg) }.map_err(|e| format!("EnumWindows failed: {e}"))?;
    Ok(scan.found)
}

#[cfg(windows)]
struct Scan {
    wanted: std::collections::HashSet<u32>,
    found: HashMap<u32, bool>,
}

#[cfg(windows)]
unsafe extern "system" fn visit(
    hwnd: windows::Win32::Foundation::HWND,
    arg: windows::Win32::Foundation::LPARAM,
) -> windows::core::BOOL {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowThreadProcessId, IsHungAppWindow, IsWindowVisible,
    };

    // SAFETY: `arg` is the pointer to the `Scan` that `responding` keeps alive during the call.
    let scan = unsafe { &mut *(arg.0 as *mut Scan) };
    // SAFETY: both calls only read the state of a window handle the system just handed out.
    unsafe {
        if IsWindowVisible(hwnd).as_bool() {
            let mut pid = 0_u32;
            GetWindowThreadProcessId(hwnd, Some(&raw mut pid));
            if scan.wanted.contains(&pid) {
                let ok = scan.found.entry(pid).or_insert(true);
                *ok &= !IsHungAppWindow(hwnd).as_bool();
            }
        }
    }
    true.into()
}

// test-tag: critical
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pid_without_a_window_is_left_out() {
        let map = responding(&[u32::MAX]).expect("the scan runs");
        assert_eq!(map.len(), 0);
    }
}
