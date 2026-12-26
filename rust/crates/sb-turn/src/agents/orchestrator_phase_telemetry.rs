//! `agents/orchestrator-phase-telemetry.ts`: the records a phase leaves behind.
//! `resolveServedIdentity` lives in sb-providers.

use sb_contracts::ContractError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionRole, ExecutionTrace, ExecutionTraceSource, PhaseOutcome,
    PhaseOutcomeStatus, PhaseOutcomeTelemetry, TaskClassification, VerifierDecision,
};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, transition_phase};
use sb_contracts::agents::providers::provider_core_interface::{ProviderServedBy, TokenUsage};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::JsString;
use sb_kernel::agent_core::routing::phase_verdict::derive_phase_verdict;
use sb_providers::agents::orchestrator_phase_telemetry::resolve_served_identity;
use sb_providers::agents::providers::provider_identity::is_chain_name;

use super::orchestrator_runtime_utils::{extract_approach_summary, normalize_failure_fingerprint};

/// The part of an assignment a trace or an outcome is written from.
#[derive(Clone, Copy)]
pub struct TelemetryAssignment<'a> {
    pub provider_name: &'a str,
    pub model_id: Option<&'a str>,
    pub role: ExecutionRole,
    pub reason: &'a str,
    pub trace_source: Option<ExecutionTraceSource>,
    pub served_by: Option<&'a ProviderServedBy>,
    pub provider: Option<&'a dyn IAIProvider>,
}

fn unconfirmed_model(assignment: &TelemetryAssignment<'_>) -> Option<bool> {
    let served_model = assignment
        .served_by
        .and_then(|served| served.model.as_deref())
        .is_some_and(|model| !model.is_empty());
    let chain = || {
        let name = assignment.provider.map(|p| p.name());
        is_chain_name(name.as_deref())
    };
    (!served_model && chain()).then_some(true)
}

pub fn to_execution_phase(phase: AgentPhase) -> ExecutionPhase {
    match phase {
        AgentPhase::Planning => ExecutionPhase::Planning,
        AgentPhase::Reflecting => ExecutionPhase::Reflecting,
        AgentPhase::Replanning => ExecutionPhase::Replanning,
        AgentPhase::Executing | AgentPhase::Complete | AgentPhase::Failed => {
            ExecutionPhase::Executing
        }
    }
}

pub fn transition_to_verifier_replan(
    state: &AgentState,
    reflection_text: Option<&JsString>,
) -> Result<AgentState, ContractError> {
    let mut enriched = state.clone();
    enriched
        .failed_approaches
        .push(extract_approach_summary(state));
    enriched.last_reflection = reflection_text
        .cloned()
        .or_else(|| state.last_reflection.clone());
    enriched.reflection_count = state.reflection_count + 1.0;
    enriched.consecutive_errors = 0.0;
    match enriched.phase {
        AgentPhase::Executing => transition_phase(
            &transition_phase(&enriched, AgentPhase::Reflecting)?,
            AgentPhase::Replanning,
        ),
        _ => transition_phase(&enriched, AgentPhase::Replanning),
    }
}

pub fn resolve_execution_trace_source(
    trace_source: Option<ExecutionTraceSource>,
    fallback: Option<ExecutionTraceSource>,
) -> ExecutionTraceSource {
    trace_source
        .or(fallback)
        .unwrap_or(ExecutionTraceSource::SupervisorStrategy)
}

pub struct ExecutionTraceParams<'a> {
    pub identity_key: &'a str,
    pub assignment: TelemetryAssignment<'a>,
    pub phase: ExecutionPhase,
    pub task: TaskClassification,
    pub source: Option<ExecutionTraceSource>,
    pub reason: Option<&'a str>,
    pub timestamp_ms: f64,
    pub chat_id: Option<&'a str>,
    pub task_run_id: Option<&'a str>,
}

/// Attributed to who served, not to the router's pick.
pub fn build_execution_trace_record(params: ExecutionTraceParams<'_>) -> ExecutionTrace {
    let assignment = params.assignment;
    let (provider, model) = resolve_served_identity(
        assignment.provider_name,
        assignment.model_id,
        assignment.served_by,
    );
    ExecutionTrace {
        provider,
        model,
        model_unconfirmed: unconfirmed_model(&assignment),
        role: assignment.role,
        phase: params.phase,
        source: params
            .source
            .unwrap_or_else(|| resolve_execution_trace_source(assignment.trace_source, None)),
        reason: params.reason.unwrap_or(assignment.reason).to_owned(),
        task: params.task,
        timestamp: params.timestamp_ms,
        identity_key: Some(params.identity_key.to_owned()),
        chat_id: params.chat_id.map(str::to_owned),
        task_run_id: params.task_run_id.map(str::to_owned),
    }
}

pub struct PhaseOutcomeParams<'a> {
    pub identity_key: &'a str,
    pub assignment: TelemetryAssignment<'a>,
    pub phase: ExecutionPhase,
    pub status: PhaseOutcomeStatus,
    pub task: TaskClassification,
    pub timestamp_ms: f64,
    pub source: Option<ExecutionTraceSource>,
    pub reason: Option<&'a JsString>,
    pub telemetry: Option<PhaseOutcomeTelemetry>,
    pub chat_id: Option<&'a str>,
    pub task_run_id: Option<&'a str>,
    pub awaits_owner: Option<bool>,
}

pub fn build_phase_outcome_record(params: PhaseOutcomeParams<'_>) -> PhaseOutcome {
    let assignment = params.assignment;
    let (provider, model) = resolve_served_identity(
        assignment.provider_name,
        assignment.model_id,
        assignment.served_by,
    );
    PhaseOutcome {
        provider,
        model,
        model_unconfirmed: unconfirmed_model(&assignment),
        role: assignment.role,
        phase: params.phase,
        source: params
            .source
            .unwrap_or_else(|| resolve_execution_trace_source(assignment.trace_source, None)),
        status: params.status,
        awaits_owner: params.awaits_owner,
        reason: params
            .reason
            .cloned()
            .unwrap_or_else(|| JsString::from(assignment.reason)),
        task: params.task,
        timestamp: params.timestamp_ms,
        identity_key: Some(params.identity_key.to_owned()),
        chat_id: params.chat_id.map(str::to_owned),
        task_run_id: params.task_run_id.map(str::to_owned),
        telemetry: build_phase_outcome_verdict_telemetry(params.status, params.telemetry),
    }
}

#[derive(Clone, Copy, Default)]
pub struct PhaseTelemetryParams<'a> {
    pub state: Option<&'a AgentState>,
    pub usage: Option<&'a TokenUsage>,
    pub verifier_decision: Option<VerifierDecision>,
    pub failure_reason: Option<&'a JsString>,
    pub project_world_fingerprint: Option<&'a str>,
}

pub fn build_phase_outcome_telemetry(
    params: PhaseTelemetryParams<'_>,
) -> Option<PhaseOutcomeTelemetry> {
    let input_tokens = params.usage.map_or(0.0, |u| u.input_tokens);
    let output_tokens = params.usage.map_or(0.0, |u| u.output_tokens);
    let retry_count = params.state.map_or(0.0, |s| s.reflection_count).max(0.0);
    let rollback_depth = params
        .state
        .map_or(0.0, |s| s.failed_approaches.len() as f64);
    let summary = params
        .failure_reason
        .cloned()
        .or_else(|| params.state.map(extract_approach_summary));
    let failure_fingerprint = normalize_failure_fingerprint(summary.as_ref());

    if params.verifier_decision.is_none()
        && input_tokens == 0.0
        && output_tokens == 0.0
        && retry_count == 0.0
        && rollback_depth == 0.0
        && failure_fingerprint.is_empty()
    {
        return None;
    }

    Some(PhaseOutcomeTelemetry {
        verifier_decision: params.verifier_decision,
        phase_verdict: None,
        phase_verdict_score: None,
        retry_count: Some(retry_count),
        rollback_depth: Some(rollback_depth),
        failure_fingerprint: Some(failure_fingerprint).filter(|f| !f.is_empty()),
        project_world_fingerprint: params
            .project_world_fingerprint
            .filter(|f| !f.is_empty())
            .map(str::to_owned),
        input_tokens: Some(input_tokens),
        output_tokens: Some(output_tokens),
    })
}

pub fn build_phase_outcome_verdict_telemetry(
    status: PhaseOutcomeStatus,
    telemetry: Option<PhaseOutcomeTelemetry>,
) -> Option<PhaseOutcomeTelemetry> {
    let verdict = derive_phase_verdict(
        Some(status),
        telemetry.as_ref().and_then(|t| t.verifier_decision),
    );
    if telemetry.is_none() && verdict.is_none() {
        return None;
    }
    let mut out = telemetry.unwrap_or_default();
    if let Some(verdict) = verdict {
        out.phase_verdict = Some(verdict.label);
        out.phase_verdict_score = Some(verdict.score);
    }
    Some(out)
}
