//! Whether a window responds. Only Windows can say. The answer comes from the window manager
//! itself (`window_hung`), asked about just the processes whose rule wants the hung flag, and only
//! when there are some. No child process is started.

use crate::ports::Responder;
use std::collections::HashMap;

/// Asks the window manager about the visible top-level windows of a few processes.
#[derive(Debug, Default, Clone, Copy)]
pub struct NativeResponder;

/// Answers that nothing is known, so no process is ever hung. For tests and for systems without windows.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoResponder;

impl Responder for NativeResponder {
    fn responding(&self, pids: &[u32]) -> Result<HashMap<u32, bool>, String> {
        if pids.is_empty() {
            return Ok(HashMap::new());
        }
        argus_core::counters::bump(argus_core::counters::Counter::NativeResponder);
        crate::window_hung::responding(pids)
    }
}

impl Responder for NoResponder {
    fn responding(&self, _pids: &[u32]) -> Result<HashMap<u32, bool>, String> {
        Ok(HashMap::new())
    }
}
