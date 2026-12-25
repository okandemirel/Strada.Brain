//! `agents/multi/workspace-lease-manager.ts`: a run's own copy of the project, seeded as a git
//! worktree or a temporary copy, and published back into the project.

use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};

/// The directory names a lease leaves out when the environment names none.
pub const DEFAULT_WORKSPACE_COPY_EXCLUDES: [&str; 6] =
    ["Library", "Temp", "Logs", "Builds", "obj", "UserSettings"];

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
pub type WorkspaceCommandFuture = LocalFuture<'static, Result<WorkspaceCommandResult, AppError>>;

pub type WorkspaceCommandRunner = Rc<dyn Fn(WorkspaceCommandParams) -> WorkspaceCommandFuture>;

mod commit;
mod lease_handle;
mod manager;
mod ownership;
mod path_filter;
mod replay;
mod salvage;
mod seed_snapshot;
mod seeding;

pub use super::derived_build_output::is_derived_build_output;
pub use super::lease_commit_ledger::{LeaseCommitLedger, read_commit_ledger};
pub use super::lease_seed_sidecar::{
    PersistedLeaseSeed, SeedStamp, read_lease_seed, write_lease_seed,
};
pub use super::workspace_commit_result::WorkspaceCommitResult;
#[cfg(any(test, feature = "test-hooks"))]
pub use crate::fsx::{coarse_clock, faults};
pub use manager::{WorkspaceLeaseManager, WorkspaceLeaseManagerOptions, WorkspaceLeaseRequest};
#[cfg(any(test, feature = "test-hooks"))]
pub use manager::{forget_salvaged_lease_roots, set_salvage_stand_in};
pub use path_filter::is_already_gone;
pub use seed_snapshot::{existed_at_seed, reconcile_seed_baseline, stamp_unchanged};
#[cfg(any(test, feature = "test-hooks"))]
pub use seeding::temp_copy::set_after_copy;
