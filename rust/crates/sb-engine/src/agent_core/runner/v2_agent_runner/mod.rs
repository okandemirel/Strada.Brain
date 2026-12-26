//! `agent-core/runner/v2-agent-runner.ts`: the unified agent loop.
//!
//! One `run` serves every mode; interactive and background differ only in the `IOStrategy` and
//! the policy its mode resolves to. The spine depends on the control plane, the event bus, the
//! model gateway and the orchestrator port, never on the orchestrator.
//!
//! - Policy warnings are logged, never raised.
//! - The gateway's events are not emitted again, and the spine does not touch the call scope:
//!   the run clock goes with the call, and the stream re-arms liveness from it.

mod arbitration;
mod checkpoints;
mod epoch;
mod helpers;
mod phases;
mod run_lifecycle;
mod step_loop;
mod waits;

pub use helpers::{map_mode, stopped_status};
pub use run_lifecycle::{V2AgentRunner, V2RunnerDeps};
pub use sb_kernel::agent_core::control::budget_scope::to_budget_usage;
pub use sb_kernel::agent_core::runner::v2_agent_runner::{ControlPlane, OpenRunResult};
