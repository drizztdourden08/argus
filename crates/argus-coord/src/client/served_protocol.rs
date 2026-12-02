//! The wire format of a served verb: `POST /api/coord/run` carries one [`ServedRequest`] and
//! answers one [`ServedReply`]. The client here and the server route share these types.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::cli::Env;

/// The route that runs one `coord` call inside the server.
pub const PATH: &str = "/api/coord/run";

/// The header that names the version of the calling binary; the server refuses another one.
pub const VERSION_HEADER: &str = "x-argus-coord";

/// The version of the calling binary, sent in [`VERSION_HEADER`].
pub const CRATE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The version of this wire format.
pub const PROTOCOL: u32 = 1;

/// The environment prefixes the server needs to run a call as the caller would.
const PREFIXES: [&str; 4] = ["COORD_", "ARGUS_", "CLAUDE_CODE_", "DASHBOARD_"];

/// The environment names the server needs to find the caller's home.
const NAMES: [&str; 3] = ["HOME", "USERPROFILE", "USERNAME"];

/// One call of `coord`, as the client sends it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServedRequest {
    /// [`PROTOCOL`].
    pub v: u32,
    /// The arguments after `coord`.
    pub argv: Vec<String>,
    /// The working directory of the caller.
    pub cwd: String,
    /// The filtered environment of the caller (see [`filter_env`]).
    pub env: BTreeMap<String, String>,
    /// Standard input, read only for a hook.
    pub stdin: String,
    /// The `COORD_HOME` the caller resolved: the server runs the call only for its own home.
    pub home: String,
}

/// What the call printed and the exit code it returns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServedReply {
    /// The exit code of the call.
    pub code: i32,
    /// Standard output.
    pub stdout: String,
    /// Standard error.
    pub stderr: String,
}

/// The variables of `env` the server may see: the `COORD_`, `ARGUS_`, `CLAUDE_CODE_` and
/// `DASHBOARD_` families, `HOME`, `USERPROFILE` and `USERNAME`.
#[must_use]
pub fn filter_env(env: &Env) -> BTreeMap<String, String> {
    env.iter()
        .filter(|(k, _)| NAMES.contains(k) || PREFIXES.iter().any(|p| k.starts_with(p)))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}
