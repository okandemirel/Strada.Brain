//! `src/agents/orchestrator-phase-telemetry.test.ts`.

#![allow(clippy::unwrap_used)]

mod a_common;

use a_common::*;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionRole, PhaseOutcome, PhaseOutcomeStatus, TaskClassification,
    TaskCriticality, TaskType, VerifierDecision,
};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, StepResult, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::{ProviderServedBy, TokenUsage};
use sb_turn::agents::orchestrator_phase_telemetry::*;

fn the_task() -> TaskClassification {
    task(TaskType::Analysis, TaskCriticality::Medium)
}

fn initial(description: &str) -> AgentState {
    create_initial_state(js(description))
}

#[test]
fn maps_execution_phases_and_verifier_decisions() {
    assert_eq!(
        to_execution_phase(AgentPhase::Planning),
        ExecutionPhase::Planning
    );
    assert_eq!(
        to_execution_phase(AgentPhase::Replanning),
        ExecutionPhase::Replanning
    );
    assert_eq!(
        to_execution_phase(AgentPhase::Executing),
        ExecutionPhase::Executing
    );
}

#[test]
fn transitions_verifier_replans_with_enriched_state() {
    let mut state = initial("");
    state.phase = AgentPhase::Executing;
    state.plan = Some(js("Inspect logs"));
    state.step_results = vec![StepResult {
        tool_name: "shell".to_owned(),
        success: true,
        summary: js("ls"),
        timestamp: 0.0,
        error_category: None,
        input_signature: None,
        target_path: None,
        command: None,
    }];

    let updated = transition_to_verifier_replan(&state, Some(&js("Need another pass"))).unwrap();

    assert_eq!(updated.phase, AgentPhase::Replanning);
    assert_eq!(updated.reflection_count, 1.0);
    assert_eq!(updated.failed_approaches.len(), 1);
    assert_eq!(updated.last_reflection, Some(js("Need another pass")));
}

#[test]
fn transitions_verifier_replans_from_planning_phase() {
    let state = initial("planning task");

    let updated = transition_to_verifier_replan(&state, Some(&js("Plan rejected"))).unwrap();

    assert_eq!(updated.phase, AgentPhase::Replanning);
    assert_eq!(updated.reflection_count, 1.0);
    assert_eq!(updated.failed_approaches.len(), 1);
    assert_eq!(updated.last_reflection, Some(js("Plan rejected")));
}

#[test]
fn builds_execution_and_outcome_telemetry_records() {
    let mut state = initial("");
    state.reflection_count = 2.0;
    state.failed_approaches = vec![js("attempt-1")];
    state.plan = Some(js("Compile project"));
    let assignment = TelemetryAssignment {
        provider_name: "claude",
        model_id: Some("sonnet"),
        role: ExecutionRole::Reviewer,
        reason: "cross-check output",
        trace_source: None,
        served_by: None,
        provider: None,
    };
    let usage = TokenUsage {
        input_tokens: 12.0,
        output_tokens: 24.0,
        ..TokenUsage::default()
    };

    let telemetry = build_phase_outcome_telemetry(PhaseTelemetryParams {
        state: Some(&state),
        usage: Some(&usage),
        verifier_decision: Some(VerifierDecision::Continue),
        ..PhaseTelemetryParams::default()
    });
    let trace = build_execution_trace_record(ExecutionTraceParams {
        identity_key: "user-1",
        assignment,
        phase: ExecutionPhase::Reflecting,
        task: the_task(),
        source: None,
        reason: None,
        timestamp_ms: 123.0,
        chat_id: None,
        task_run_id: Some("task-1"),
    });
    let outcome = build_phase_outcome_record(PhaseOutcomeParams {
        identity_key: "user-1",
        assignment,
        phase: ExecutionPhase::Reflecting,
        status: PhaseOutcomeStatus::Continued,
        task: the_task(),
        timestamp_ms: 124.0,
        source: None,
        reason: None,
        telemetry,
        chat_id: None,
        task_run_id: None,
        awaits_owner: None,
    });

    assert_eq!(trace.provider, "claude");
    assert_eq!(trace.role, ExecutionRole::Reviewer);
    assert_eq!(trace.phase, ExecutionPhase::Reflecting);
    assert_eq!(trace.timestamp, 123.0);
    assert_eq!(trace.task_run_id.as_deref(), Some("task-1"));
    let got = outcome.telemetry.unwrap();
    assert_eq!(got.verifier_decision, Some(VerifierDecision::Continue));
    assert_eq!(got.input_tokens, Some(12.0));
    assert_eq!(got.output_tokens, Some(24.0));
    assert_eq!(got.retry_count, Some(2.0));
    assert_eq!(got.rollback_depth, Some(1.0));
    assert!(got.phase_verdict.is_some());
}

fn served(provider: &str, model: Option<&str>) -> ProviderServedBy {
    ProviderServedBy {
        provider: provider.to_owned(),
        model: model.map(str::to_owned),
    }
}

fn assigned(served_by: Option<&ProviderServedBy>) -> TelemetryAssignment<'_> {
    TelemetryAssignment {
        provider_name: "openai",
        model_id: Some("gpt-5"),
        role: ExecutionRole::Planner,
        reason: "router pick",
        trace_source: None,
        served_by,
        provider: None,
    }
}

fn planning_outcome(assignment: TelemetryAssignment<'_>) -> PhaseOutcome {
    build_phase_outcome_record(PhaseOutcomeParams {
        identity_key: "u",
        assignment,
        phase: ExecutionPhase::Planning,
        status: PhaseOutcomeStatus::Approved,
        task: the_task(),
        timestamp_ms: 1.0,
        source: None,
        reason: None,
        telemetry: None,
        chat_id: None,
        task_run_id: None,
        awaits_owner: None,
    })
}

#[test]
fn stamps_the_served_provider_and_model_on_the_outcome_and_the_trace() {
    let by = served("opencode2", Some("oc-large"));
    let outcome = planning_outcome(assigned(Some(&by)));
    let trace = build_execution_trace_record(ExecutionTraceParams {
        identity_key: "u",
        assignment: assigned(Some(&by)),
        phase: ExecutionPhase::Planning,
        task: the_task(),
        source: None,
        reason: None,
        timestamp_ms: 1.0,
        chat_id: None,
        task_run_id: None,
    });
    assert_eq!(outcome.provider, "opencode2");
    assert_eq!(outcome.model.as_deref(), Some("oc-large"));
    assert_eq!(trace.provider, "opencode2");
    assert_eq!(trace.model.as_deref(), Some("oc-large"));
}

#[test]
fn does_not_pair_a_sibling_with_the_assigned_model_when_the_siblings_model_is_unknown() {
    let by = served("opencode2", None);
    let outcome = planning_outcome(assigned(Some(&by)));
    assert_eq!(outcome.provider, "opencode2");
    assert_eq!(outcome.model, None);
}

#[test]
fn keeps_the_assigned_model_when_the_assigned_provider_itself_served_without_naming_one() {
    let by = served("openai", None);
    let outcome = planning_outcome(assigned(Some(&by)));
    assert_eq!(outcome.provider, "openai");
    assert_eq!(outcome.model.as_deref(), Some("gpt-5"));
}

#[test]
fn falls_back_to_the_assignment_when_nothing_reported_who_served() {
    let outcome = planning_outcome(assigned(None));
    assert_eq!(outcome.provider, "openai");
    assert_eq!(outcome.model.as_deref(), Some("gpt-5"));
}
