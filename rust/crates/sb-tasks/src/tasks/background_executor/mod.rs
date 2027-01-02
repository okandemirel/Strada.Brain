//! `tasks/background-executor.ts`: the queue and its slots, one task run from admission to
//! result, lease publication, branch integration, the run budget, goal projection, the reapers
//! and mission recovery.

mod branch_integration;
mod goal_projection;
mod lease_publication;
mod lineage;
mod log;
mod mission_recovery;
mod noop_io;
mod ports;
mod run_budget;
mod scheduler;
mod supervision;
mod task_run;
#[cfg(any(test, feature = "test-hooks"))]
mod test_hooks;

pub use ports::{
    ExecutorTasks, HostRunners, LeaseSource, RunWallet, RunnerSource, SupervisorAdmitter,
    admission_hook,
};
pub use sb_config::config::config_types::defaults::DEFAULT_TASK_INACTIVITY_TIMEOUT_MS;
pub use sb_providers::agents::providers::provider_outage::set_live_chain_member_names;
pub use scheduler::{
    BackgroundExecutor, BackgroundExecutorOptions, CommittedInfo, CommittedListener, DesignDocs,
    DevKnowledgeHook,
};
pub use supervision::MIN_INACTIVITY_OVER_STREAM_RATIO;
pub use task_run::{DevKnowledgeNote, WorkerRunOutput, WorkerRunParams};
#[cfg(any(test, feature = "test-hooks"))]
pub use test_hooks::MethodStubs;
