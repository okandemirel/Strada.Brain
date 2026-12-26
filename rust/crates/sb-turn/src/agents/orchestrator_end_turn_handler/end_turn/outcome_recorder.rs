//! The phase outcome every handler records, with its telemetry built from the same facts.

use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, PhaseOutcomeStatus, VerifierDecision,
};
use sb_contracts::agents::agent_state::AgentState;
use sb_js::JsString;

use crate::agents::orchestrator_intervention_pipeline::InterventionError;
use crate::agents::orchestrator_loop_shared::{
    BuildPhaseOutcomeTelemetryParams, RecordPhaseOutcomeParams,
};
use crate::agents::orchestrator_reflection_handler::types::HandlerCore;

pub struct Outcome<'a> {
    pub phase: ExecutionPhase,
    pub status: PhaseOutcomeStatus,
    pub reason: JsString,
    pub awaits_owner: Option<bool>,
    /// The state the telemetry is built from.
    pub state: &'a AgentState,
    pub verifier_decision: Option<VerifierDecision>,
    pub failure_reason: Option<&'a JsString>,
}

pub fn record(core: &HandlerCore, outcome: Outcome<'_>) -> Result<(), InterventionError> {
    let telemetry = (core.build_phase_outcome_telemetry)(BuildPhaseOutcomeTelemetryParams {
        state: Some(outcome.state),
        usage: core.response_usage.as_ref(),
        verifier_decision: outcome.verifier_decision,
        failure_reason: outcome.failure_reason,
    })?;
    (core.record_phase_outcome)(RecordPhaseOutcomeParams {
        chat_id: core.chat_id.clone(),
        identity_key: core.identity_key.clone(),
        assignment: core.current_assignment.clone(),
        phase: outcome.phase,
        status: outcome.status,
        task: core.execution_strategy.task,
        reason: Some(outcome.reason),
        telemetry,
        awaits_owner: outcome.awaits_owner,
    })?;
    Ok(())
}
