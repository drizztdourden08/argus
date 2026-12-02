//! The router (`coord.mjs`): every verb and alias, the project lookup, the error to exit code
//! map, and the exit 120 of a verb that is not ported yet.
//!
//! A verb that is not in the ported table returns [`NOT_PORTED`] at once: before the project
//! lookup, before any read of stdin and before any file is touched, so the shim can run the Node
//! verb with nothing done twice. Help and an unknown verb are answered here and touch nothing.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::args::{Options, parse_args};
use super::exit::{CoordError, NOT_PORTED, Outcome, report};
use super::invocation::Invocation;
use super::shadow;
use super::usage::USAGE;
use crate::who::find_project;

/// The state a verb runs with.
pub struct Call<'a> {
    /// The streams, environment, working directory and clock.
    pub inv: &'a mut Invocation,
    /// The words after the verb. `entry` and `purge` keep the typed verb as the first word.
    pub positional: Vec<String>,
    /// The options.
    pub options: Options,
    /// The project, resolved for the verbs that need one (every verb but `hook`, `portfolio`,
    /// `dashboard`, `lead`, `wake-fault`, `proc` and `activity`).
    pub project: Option<String>,
}

/// A verb group that is served here.
pub type Handler = fn(&mut Call<'_>) -> Outcome;

/// A ported verb group: its module name (the value of the `VERBS` table of `coord.mjs`) and its
/// handler.
pub type Entry = (&'static str, Handler);

/// Every verb and alias, with the module that serves it.
const VERBS: [(&str, &str); 44] = [
    ("hook", "hook"),
    ("dashboard", "dashboard"),
    ("thread", "thread"),
    ("agent", "agent"),
    ("item", "item"),
    ("test", "test"),
    ("types", "types"),
    ("build", "build"),
    ("launcher", "launcher"),
    ("ask", "entry"),
    ("decide", "entry"),
    ("notify", "entry"),
    ("message", "entry"),
    ("note", "entry"),
    ("answer", "entry"),
    ("entry", "entry"),
    ("lock", "lock"),
    ("action", "action"),
    ("todo", "action"),
    ("log", "log"),
    ("inbox", "inbox"),
    ("board", "board"),
    ("sync", "sync"),
    ("check", "check"),
    ("tick", "tick"),
    ("dispatch", "dispatch"),
    ("purge", "purge"),
    ("restore", "purge"),
    ("trash", "purge"),
    ("portfolio", "portfolio"),
    ("lead", "lead"),
    ("ping", "ping"),
    ("wake", "wake"),
    ("wake-fault", "wakefault"),
    ("stall", "stall"),
    ("proc", "proc"),
    ("activity", "activity"),
    ("run", "run"),
    ("worktree", "worktree"),
    ("remote", "remote"),
    ("pr", "pr"),
    ("dep", "dep"),
    ("demo", "demo"),
    ("handover", "handover"),
];

/// These modules work outside any project and find their own caller when they need one.
const NO_PROJECT: [&str; 12] = [
    "hook",
    "demo",
    "portfolio",
    "dashboard",
    "lead",
    "wake",
    "wakefault",
    "proc",
    "activity",
    "remote",
    "stall",
    "types",
];

/// These modules serve several verbs and are told which one was typed.
const TAKES_VERB: [&str; 2] = ["entry", "purge"];

/// The module that serves a verb or alias.
#[must_use]
pub fn module_of(verb: &str) -> Option<&'static str> {
    VERBS.iter().find(|(v, _)| *v == verb).map(|(_, m)| *m)
}

/// The modules the server runs in place of the CLI: the work, thread and agent groups. The remote
/// verbs, `dashboard`, `demo` and anything that starts a process stay on the CLI.
const SERVED: [&str; 17] = [
    "thread", "dispatch", "board", "purge", "tick", "sync", "item", "test", "types", "entry",
    "action", "lock", "log", "inbox", "agent", "build", "launcher",
];

/// Whether the call is a `hook`.
#[must_use]
pub fn is_hook(argv: &[String]) -> bool {
    parse_args(argv)
        .positional
        .first()
        .is_some_and(|verb| module_of(verb) == Some("hook"))
}

/// Whether the server may run the call: every hook but `listen`, and the served groups.
#[must_use]
pub fn is_served(argv: &[String]) -> bool {
    let args = parse_args(argv);
    let Some((verb, rest)) = args.positional.split_first() else {
        return false;
    };
    match module_of(verb) {
        Some("hook") => rest.first().is_some_and(|event| event != "listen"),
        Some(module) => SERVED.contains(&module),
        None => false,
    }
}

/// The verb and its positional words, as the shadow guard reads them.
fn shadow_words(verb: &str, positional: &[String], module: &str) -> Vec<String> {
    if TAKES_VERB.contains(&module) {
        return positional.to_vec();
    }
    let mut words = vec![verb.to_owned()];
    words.extend_from_slice(positional);
    words
}

fn help(inv: &mut Invocation) -> i32 {
    inv.say(&[USAGE]);
    0
}

fn unknown(inv: &mut Invocation, verb: &str) -> i32 {
    inv.warn(&format!("Unknown verb \"{verb}\".\n\n{USAGE}"));
    1
}

/// A hook must never break the session it runs in: any error or panic is exit 0 and no output.
fn run_hook(handler: Handler, call: &mut Call<'_>) -> i32 {
    match catch_unwind(AssertUnwindSafe(|| handler(call))) {
        Ok(Err(CoordError::Exit(code))) => code,
        _ => 0,
    }
}

fn run_verb(handler: Handler, call: &mut Call<'_>) -> i32 {
    match handler(call) {
        Ok(()) => 0,
        Err(e) => report(&e, &mut call.inv.stderr),
    }
}

fn with_project(inv: &mut Invocation, options: &Options) -> Result<String, i32> {
    let sid = inv.env.session_id().map(str::to_owned);
    find_project(&inv.env, &inv.cwd, options, sid.as_deref())
        .map_err(|e| report(&e, &mut inv.stderr))
}

/// Runs one call of `coord`: the verbs in `ported` are served, every other verb answers
/// [`NOT_PORTED`]. Returns the exit code of the process.
pub fn dispatch(inv: &mut Invocation, ported: &[Entry]) -> i32 {
    let args = parse_args(&inv.argv);
    let Some((verb, rest)) = args.positional.split_first() else {
        return help(inv);
    };
    if verb == "help" {
        return help(inv);
    }
    let Some(module) = module_of(verb) else {
        return unknown(inv, verb);
    };
    let Some((_, handler)) = ported.iter().find(|(m, _)| *m == module) else {
        return NOT_PORTED;
    };
    let mut positional = rest.to_vec();
    if TAKES_VERB.contains(&module) {
        positional.insert(0, verb.clone());
    }
    let project = if NO_PROJECT.contains(&module) {
        None
    } else {
        match with_project(inv, &args.options) {
            Ok(project) => Some(project),
            Err(code) => return code,
        }
    };
    if module != "hook" {
        let words = shadow_words(verb, &positional, module);
        if let Err(e) = shadow::guard(inv, &args.options, project.as_deref(), &words) {
            return report(&e, &mut inv.stderr);
        }
    }
    let mut call = Call {
        inv,
        positional,
        options: args.options,
        project,
    };
    if module == "hook" {
        run_hook(*handler, &mut call)
    } else {
        run_verb(*handler, &mut call)
    }
}
