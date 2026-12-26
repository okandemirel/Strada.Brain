//! The errors this crate itself raises.

use crate::agent_core::runner::agent_runner::RunnerMode;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EngineError {
    #[error(
        "Unknown agent-core flag set id \"{wanted}\" (set via AGENT_CORE_FLAG_SET). Legal set ids: {legal}."
    )]
    UnknownFlagSet { wanted: String, legal: String },
    #[error(
        "selectAgentRunner({}): the host orchestrator lacks the Agent Core wiring hooks (createAgentCorePort/getAgentCoreClock). The v1 pass-through was deleted in cutover Step 5 — construct the host with the real port wiring (see v2-agent-runner.integration.test.ts buildHarness).",
        .mode.as_str()
    )]
    MissingWiringHooks { mode: RunnerMode },
}
