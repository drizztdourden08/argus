//! The cargo `target` folders of every known project and worktree. Nothing else prunes them. The service prunes once
//! after the start, then daily, and on demand: the rule is in `argus-targets`. Shadow and preview mode prune nothing.

use std::sync::{Arc, Mutex, PoisonError};

use argus_core::ApiError;
use argus_core::ErrorCode;
use argus_core::clock::now_ms;
use argus_store::{ActivityLevel, NewActivity};
use argus_targets::{Info, Outcome};
use argus_worktrees::RealFs;

use crate::services::places;
use crate::{ServeOptions, Services};

mod config;
mod timer;

const KIND: &str = "cargo-targets";

/// How the target prune starts.
#[derive(Clone)]
pub struct TargetOptions {
    /// Run the service.
    pub enabled: bool,
    /// Prune on a timer: once after `cargoTargets.startDelayMs`, then daily.
    pub timers: bool,
}

impl Default for TargetOptions {
    fn default() -> Self {
        TargetOptions {
            enabled: true,
            timers: true,
        }
    }
}

/// The last prune of this run.
#[derive(Default)]
pub struct TargetService {
    last: Mutex<Option<Outcome>>,
}

impl TargetService {
    /// The last prune of this run.
    #[must_use]
    pub fn last_prune(&self) -> Option<Outcome> {
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn remember(&self, outcome: &Outcome) {
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = Some(outcome.clone());
    }
}

pub(crate) fn build(_svc: &Services, opts: &ServeOptions) -> Option<Arc<TargetService>> {
    opts.targets
        .enabled
        .then(|| Arc::new(TargetService::default()))
}

pub(crate) fn start(svc: &Arc<Services>) {
    let runs = svc.tasks.runs(crate::services::tasks::Timer::Targets);
    if svc.targets.is_some() && runs && !svc.shadow && !svc.preview {
        timer::start(svc);
    }
}

pub(crate) fn stop(svc: &Services) {
    timer::stop(svc);
}

fn service(svc: &Services) -> Result<&Arc<TargetService>, ApiError> {
    svc.targets
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("the cargo target service is not running"))
}

/// The target folders now, with what the next prune would do. Blocks: the disk.
pub(crate) fn report(svc: &Services) -> Result<Vec<Info>, ApiError> {
    service(svc)?;
    let options = config::options(svc);
    let now = now_ms();
    Ok(places::known(svc)
        .iter()
        .filter_map(|place| argus_targets::inspect(&RealFs, place, &options, now))
        .collect())
}

fn note(svc: &Services, level: ActivityLevel, text: String) {
    svc.activity.add(NewActivity::new(KIND, level, text));
}

fn logged(svc: &Services, outcome: &Outcome, on_demand: bool) {
    if on_demand || !outcome.is_quiet() {
        let level = if outcome.failed.is_empty() {
            ActivityLevel::Info
        } else {
            ActivityLevel::Warn
        };
        note(svc, level, outcome.summary());
    }
}

/// Prunes now. Blocks: the disk. Not in shadow mode, and not before every project's worktrees were scanned once, so
/// that every worktree is a place.
pub(crate) fn prune(svc: &Services, on_demand: bool) -> Result<Outcome, ApiError> {
    let targets = service(svc)?;
    if svc.shadow {
        return Err(ApiError::new(
            ErrorCode::ReadOnly,
            "shadow mode: Argus prunes no cargo target",
        ));
    }
    if !places::worktrees_known(svc) {
        let why = "the worktrees were not scanned yet";
        note(
            svc,
            ActivityLevel::Warn,
            format!("cargo target prune skipped: {why}"),
        );
        return Err(ApiError::new(ErrorCode::Conflict, why));
    }
    let places = places::known(svc);
    let outcome = argus_targets::prune(&RealFs, &places, &config::options(svc), now_ms());
    targets.remember(&outcome);
    logged(svc, &outcome, on_demand);
    Ok(outcome)
}
