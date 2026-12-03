//! The one-way copy job: the chats and folders of one account are copied onto another so the
//! target ends up as the source is. It is the sync a switch runs (current onto next) and a manual
//! action on its own; the two-way merge in [`super::job`] stays as the other manual action.
//!
//! It reuses the sync pipeline: scan, plan, backup, write, then a re-plan that must be empty.
//! Nothing the target alone holds is deleted (see `catalog::plan::onto`).

use serde::{Deserialize, Serialize};

use super::drive::{apply_planned, drive, opening_summary};
use super::job::{
    Env, Mode, Phase, Planned, Progress, Run, Scan, ScopeScan, Summary, kind_of, presence_after,
    scan,
};
use super::steps::StepSink;
use crate::catalog::plan::{Plan, ScopeData, ensure_distinct, plan_onto_scopes};
use crate::sidebar::{fresh_folder_id, plan_folders_onto};
use crate::types::Scope;

/// Which way a copy goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    /// The scope that is read; never written.
    pub source: Scope,
    /// The scope that ends up as the source is.
    pub target: Scope,
}

/// The chat plan of a copy, made from the records the scan already read. A source with no chat
/// folder gives an empty plan; a target with none is planned as an empty scope.
fn onto_plan(env: &Env, scan: &Scan, route: &Route) -> Result<Plan, String> {
    ensure_distinct(&route.source, &route.target)?;
    let data = |scope: &Scope| {
        scan.scopes
            .iter()
            .find(|s| &s.scope == scope)
            .map(ScopeScan::data)
    };
    let Some(source) = data(&route.source) else {
        return Ok(Plan::default());
    };
    let target = data(&route.target).unwrap_or_else(|| ScopeData::empty(route.target.clone()));
    Ok(plan_onto_scopes(source, target, env.transcripts))
}

fn plan_onto(env: &Env, scan: Scan, route: &Route) -> Result<Planned, String> {
    let catalog = onto_plan(env, &scan, route)?;
    let kinds = catalog.changes.iter().map(|c| kind_of(&scan, c)).collect();
    let presence = presence_after(&scan, &catalog);
    let pair = (route.source.name(), route.target.name());
    let folders = plan_folders_onto(
        &scan.keys,
        &presence,
        (&pair.0, &pair.1),
        &mut fresh_folder_id,
    )?;
    Ok(Planned {
        scan,
        catalog,
        kinds,
        folders,
        target: Some(route.target.clone()),
    })
}

/// Scans and plans a one-way copy.
///
/// # Errors
/// When a record, the sidebar or a plan step cannot be read or made.
pub fn scan_and_plan_onto(env: &Env, route: &Route) -> Result<Planned, String> {
    plan_onto(env, scan(env)?, route)
}

/// Runs the one-way copy. A dry run returns after the plan. An apply refuses while Claude
/// Desktop runs, then backs up, writes the chat files and the sidebar storage and checks that a
/// new plan is empty. On an error the progress callback sees phase `failed`.
///
/// # Errors
/// With a message for the owner: Claude is running, a read or write failed, or the check found
/// changes left (the backup is then named in the message).
pub fn run_onto(
    env: &Env,
    route: &Route,
    mode: Mode,
    sink: &dyn StepSink,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, String> {
    drive(env, mode, sink, on_progress, |run| {
        run_inner(run, route, mode)
    })
}

fn run_inner(run: &mut Run, route: &Route, mode: Mode) -> Result<Summary, String> {
    let env = run.env;
    let scanned = scan(env)?;
    run.phase(Phase::Plan);
    let planned = plan_onto(env, scanned, route)?;
    let summary = opening_summary(mode, &planned, env.accounts);
    apply_planned(run, &planned, summary, "copy", &|env| {
        scan_and_plan_onto(env, route)
    })
}
