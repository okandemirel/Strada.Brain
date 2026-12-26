//! What the execution trace records of a step.

use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::providers::provider_core_interface::ProviderServedBy;

use super::helpers::trace_phase;
use crate::agent_core::runner::agent_runner::AgentRunRequest;
use crate::agent_core::runner::orchestrator_port::{
    PreparedIteration, RecordExecutionTraceParams, RunSetup,
};

pub(super) fn trace_params(
    request: &AgentRunRequest,
    prepared: &PreparedIteration,
    state: &AgentState,
    setup: &RunSetup,
    served_by: Option<&ProviderServedBy>,
) -> RecordExecutionTraceParams {
    let mut assignment = prepared.current_assignment.clone();
    // The trace names who served, when the chain reported it.
    if let Some(served_by) = served_by {
        assignment.served_by = Some(served_by.clone());
    }
    RecordExecutionTraceParams {
        chat_id: Some(request.chat_id.clone()),
        identity_key: setup.identity_key.clone(),
        assignment,
        phase: trace_phase(state.phase),
        task: prepared.execution_strategy.task,
        task_run_id: request.task_run_id.clone(),
    }
}
