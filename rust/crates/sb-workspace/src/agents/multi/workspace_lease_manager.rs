//! What this crate names of `agents/multi/workspace-lease-manager.ts`; the manager itself is a
//! later unit's.

use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};

/// The directory names a lease leaves out when the environment names none.
pub const DEFAULT_WORKSPACE_COPY_EXCLUDES: [&str; 6] = [
    "Library",
    "Temp",
    "Logs",
    "Builds",
    "obj",
    "UserSettings",
];

/// The parameters of one command.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkspaceCommandParams {
    pub command: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub timeout_ms: f64,
    /// Byte ceiling for captured output.
    pub max_output: Option<f64>,
    /// Extra process environment; a `None` value is `undefined`.
    pub env: Option<Vec<(String, Option<String>)>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkspaceCommandResult {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
    pub timed_out: bool,
    pub duration_ms: f64,
}

/// The promise a runner returns: the command is already running when the runner is called, and
/// awaiting this is awaiting that promise. An error is its rejection.
pub type WorkspaceCommandFuture =
    LocalFuture<'static, Result<WorkspaceCommandResult, AppError>>;

pub type WorkspaceCommandRunner = Rc<dyn Fn(WorkspaceCommandParams) -> WorkspaceCommandFuture>;
