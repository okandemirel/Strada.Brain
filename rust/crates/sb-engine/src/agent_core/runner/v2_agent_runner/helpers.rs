//! The spine's pure shape adapters.

use sb_contracts::agent_core::events::agent_event::EmittableEvent;
use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_contracts::agents::supervisor::supervisor_types::WorkerUsageEvent;
use sb_kernel::agent_core::control::failure_ledger::Finalize;
use sb_kernel::agent_core::control::policy::RunMode;
use sb_rt::CancelReason;

use crate::agent_core::runner::agent_runner::{RunnerMode, TerminalStatus};

/// `"worker"` is the delegate's policy; the other three names are the same.
pub fn map_mode(mode: RunnerMode) -> RunMode {
    match mode {
        RunnerMode::Interactive => RunMode::Interactive,
        RunnerMode::Background => RunMode::Background,
        RunnerMode::Worker => RunMode::Delegate,
        RunnerMode::SupervisorNode => RunMode::SupervisorNode,
    }
}

pub(super) fn is_interactive(mode: RunnerMode) -> bool {
    mode == RunnerMode::Interactive
}

/// The status of a run a verdict stopped before the model said done. A graceful finalize winds
/// the run down cleanly; it does not mean the task succeeded. An interactive chat keeps its
/// status (the person read the notice); a stopped background or worker run is failed.
pub fn stopped_status(
    finalize: Finalize,
    mode: RunnerMode,
    current: TerminalStatus,
    reason: &CancelReason,
) -> TerminalStatus {
    if finalize == Finalize::Hard {
        return TerminalStatus::Failed;
    }
    if is_interactive(mode) {
        return current;
    }
    // A /cancel or a parent's wind-down is not the worker's failure.
    if reason.is_benign() {
        return current;
    }
    // A budget stop is an outcome to judge, not a failure to retry.
    if matches!(reason, CancelReason::BudgetExhausted { .. }) {
        return TerminalStatus::Blocked;
    }
    TerminalStatus::Failed
}

/// Adds a call's usage to the run's total.
pub(super) fn merge_usage(
    acc: Option<&WorkerUsageEvent>,
    provider: &str,
    usage: Option<&TokenUsage>,
) -> WorkerUsageEvent {
    let acc_of = |of: fn(&WorkerUsageEvent) -> Option<f64>| acc.and_then(of).unwrap_or(0.0);
    let new_of = |of: fn(&TokenUsage) -> Option<f64>| usage.and_then(of).unwrap_or(0.0);
    WorkerUsageEvent {
        provider: provider.to_owned(),
        model: None,
        input_tokens: acc_of(|a| Some(a.input_tokens)) + new_of(|u| Some(u.input_tokens)),
        output_tokens: acc_of(|a| Some(a.output_tokens)) + new_of(|u| Some(u.output_tokens)),
        // Kept apart: the three are billed at different rates.
        cache_creation_input_tokens: Some(
            acc_of(|a| a.cache_creation_input_tokens) + new_of(|u| u.cache_creation_input_tokens),
        ),
        cache_read_input_tokens: Some(
            acc_of(|a| a.cache_read_input_tokens) + new_of(|u| u.cache_read_input_tokens),
        ),
    }
}

/// The result's usage. The cache counts are parts of the input, so they are not in the total.
pub(super) fn to_result_usage(usage: Option<&WorkerUsageEvent>) -> Option<TokenUsage> {
    let usage = usage?;
    let cache_creation = usage.cache_creation_input_tokens.unwrap_or(0.0);
    let cache_read = usage.cache_read_input_tokens.unwrap_or(0.0);
    Some(TokenUsage {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        total_tokens: usage.input_tokens + usage.output_tokens,
        cache_creation_input_tokens: (cache_creation > 0.0).then_some(cache_creation),
        cache_read_input_tokens: (cache_read > 0.0).then_some(cache_read),
        cache_read_field: None,
    })
}

/// A `phase.changed` event only when the phase moved.
pub(super) fn phase_changed_event(from: AgentPhase, to: AgentPhase) -> Option<EmittableEvent> {
    (from != to).then_some(EmittableEvent::PhaseChanged { from, to })
}

/// The execution trace's name of a phase.
pub(super) fn trace_phase(phase: AgentPhase) -> &'static str {
    match phase {
        AgentPhase::Planning => "planning",
        AgentPhase::Reflecting => "reflecting",
        AgentPhase::Replanning => "replanning",
        _ => "executing",
    }
}
