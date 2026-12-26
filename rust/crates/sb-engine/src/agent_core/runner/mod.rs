//! `agent-core/runner/`: the run's façade, the unified loop and what builds it.

pub mod agent_runner;
pub mod assemble_step_context;
pub mod flags;
pub mod orchestrator_port;
pub mod runner_factory;
pub mod setup_input;
pub mod v2_agent_runner;

pub use agent_runner::{
    AgentRunEvent, AgentRunRequest, AgentRunResult, AgentRunner, IOStrategy, ParentRunScope,
    RunnerMode, TerminalStatus, VisibleChunk, to_worker_run_result,
};
pub use flags::{FlagSet, LEGAL_FLAG_SETS, PRODUCTION_DEFAULT_FLAG_SET_ID, resolve_flag_set_by_id};
pub use runner_factory::{RunnerHostOrchestrator, select_agent_runner};
pub use v2_agent_runner::{ControlPlane, OpenRunResult, V2AgentRunner, V2RunnerDeps, map_mode};
