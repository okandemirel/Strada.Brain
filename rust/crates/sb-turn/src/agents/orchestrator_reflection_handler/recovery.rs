//! Loop recovery inside a background turn: what each gate says to it and what the loop does with
//! its answer.

use sb_contracts::agent_core::routing::routing_types::{PhaseOutcomeStatus, VerifierDecision};
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::tasks::types::{TaskProgressKind, TaskProgressSignal, TaskProgressUpdate};
use sb_js::JsString;
use sb_verify::agents::autonomy::control_loop_tracker::ControlLoopGateKind;

use super::types::{BgHandlerContext, HandlerCore, HandlerResult, LoopAction};
use crate::agents::orchestrator_end_turn_handler::end_turn::mode::CompletionMode;
use crate::agents::orchestrator_end_turn_handler::end_turn::outcome_recorder::{Outcome, record};
use crate::agents::orchestrator_intervention_pipeline::{
    LoopRecoveryAction, LoopRecoveryIntervention,
};
use crate::agents::orchestrator_loop_recovery_call::{
    LoopRecoveryCall, bg_params, run_bg_loop_recovery,
};
use crate::agents::orchestrator_loop_shared::push_continuation_messages;
use crate::agents::orchestrator_loop_utils::{
    apply_reflection_continuation, handle_verifier_replan,
};
use crate::agents::orchestrator_phase_telemetry::transition_to_verifier_replan;

pub(crate) const PLEASE_CONTINUE: &str = "Please continue.";
pub(crate) const REPLAN_REQUESTED: &str = "Loop recovery requested a different approach.";

/// What one gate tells loop recovery, and the progress lines for its answer.
#[derive(Clone)]
pub(crate) struct BgLoopRecoveryDirective {
    pub kind: ControlLoopGateKind,
    pub reason: JsString,
    pub gate: JsString,
    pub fallback_gate: JsString,
    pub replan_progress_message: &'static str,
    pub default_progress_kind: TaskProgressKind,
    pub default_progress_message: &'static str,
}

impl BgLoopRecoveryDirective {
    fn new(
        kind: ControlLoopGateKind,
        reason: JsString,
        gate: JsString,
        replan_progress_message: &'static str,
        default_progress_kind: TaskProgressKind,
        default_progress_message: &'static str,
    ) -> Self {
        Self {
            kind,
            reason,
            fallback_gate: gate.clone(),
            gate,
            replan_progress_message,
            default_progress_kind,
            default_progress_message,
        }
    }

    pub fn clarification(gate: JsString) -> Self {
        Self::new(
            ControlLoopGateKind::ClarificationInternalContinue,
            "Clarification review kept the task internal.".into(),
            gate,
            "Loop recovery requested a replan after clarification review.",
            TaskProgressKind::Clarification,
            "Clarification review kept the task internal",
        )
    }

    pub fn raw_boundary(gate: JsString) -> Self {
        Self::new(
            ControlLoopGateKind::VisibilityInternalContinue,
            "Visibility boundary kept the task internal.".into(),
            gate,
            "Loop recovery requested a replan after visibility review.",
            TaskProgressKind::Visibility,
            "Visibility boundary kept the task internal",
        )
    }

    pub fn verifier_continue(summary: JsString, gate: JsString) -> Self {
        Self::new(
            ControlLoopGateKind::VerifierContinue,
            summary,
            gate,
            "Loop recovery requested a replan after repeated verifier feedback.",
            TaskProgressKind::Verification,
            "Verification required before completion",
        )
    }

    pub fn rejected_draft(gate: JsString) -> Self {
        Self::new(
            ControlLoopGateKind::VisibilityInternalContinue,
            "Visibility boundary rejected the draft.".into(),
            gate,
            "Loop recovery requested a replan after the draft was rejected.",
            TaskProgressKind::Visibility,
            "Visibility boundary rejected the draft",
        )
    }
}

pub(crate) fn emit(
    core: &HandlerCore,
    bg: &BgHandlerContext,
    kind: TaskProgressKind,
    message: &str,
) -> Result<(), crate::agents::orchestrator_intervention_pipeline::InterventionError> {
    let signal = (bg.build_structured_progress_signal)(
        &core.prompt,
        &bg.progress_title,
        TaskProgressSignal {
            kind,
            message: message.into(),
            user_summary: None,
            reason: None,
            files: None,
            tool_names: None,
            delegation_type: None,
        },
        Some(bg.progress_language),
    )?;
    (bg.emit_progress)(TaskProgressUpdate::Signal(signal))?;
    Ok(())
}

fn push(core: &HandlerCore, gate: &JsString) {
    push_continuation_messages(
        core.response_text.as_ref(),
        &mut core.session.borrow_mut().messages,
        gate,
    );
}

pub(crate) fn non_empty(text: Option<&JsString>) -> Option<&JsString> {
    text.filter(|t| !t.is_empty())
}

/// `{ flow: "blocked" }` of a recovery that stopped the run with a message.
pub(crate) fn blocked_by(recovery: &LoopRecoveryIntervention) -> Option<LoopAction> {
    (recovery.action == LoopRecoveryAction::Blocked)
        .then(|| non_empty(recovery.message.as_ref()))
        .flatten()
        .map(|message| LoopAction::Blocked {
            visible_text: message.clone(),
            status: None,
            awaits_answer: None,
        })
}

/// The gate of a recovery that asked for a replan.
pub(crate) fn replan_gate(recovery: &LoopRecoveryIntervention) -> Option<&JsString> {
    if recovery.action == LoopRecoveryAction::Replan {
        non_empty(recovery.gate.as_ref())
    } else {
        None
    }
}

/// `applyBgLoopRecoveryResult`. `default_continue_state` is the state the loop goes on with where
/// recovery asks for nothing else; without one the reflection moves the state on.
pub(crate) fn apply_bg_loop_recovery_result(
    recovery: &LoopRecoveryIntervention,
    core: &HandlerCore,
    bg: &BgHandlerContext,
    agent_state: &AgentState,
    directive: &BgLoopRecoveryDirective,
    default_continue_state: Option<AgentState>,
) -> HandlerResult {
    if let Some(blocked) = blocked_by(recovery) {
        return Ok(blocked);
    }

    if let Some(gate) = replan_gate(recovery) {
        let reason = recovery
            .summary
            .clone()
            .unwrap_or_else(|| REPLAN_REQUESTED.into());
        let new_state = handle_verifier_replan(
            agent_state,
            &mut core.execution_journal.borrow_mut(),
            core.response_text.as_ref(),
            &reason,
            None,
        )?;
        push(core, gate);
        emit(
            core,
            bg,
            TaskProgressKind::LoopRecovery,
            directive.replan_progress_message,
        )?;
        return Ok(LoopAction::Continue { new_state });
    }

    let new_state = match default_continue_state {
        Some(state) => state,
        None => apply_reflection_continuation(agent_state, core.response_text.as_ref(), false)?,
    };
    push(
        core,
        recovery.gate.as_ref().unwrap_or(&directive.fallback_gate),
    );
    emit(
        core,
        bg,
        directive.default_progress_kind,
        directive.default_progress_message,
    )?;
    Ok(LoopAction::Continue { new_state })
}

pub(crate) async fn run_recovery(
    core: HandlerCore,
    bg: BgHandlerContext,
    mode: CompletionMode,
    call: LoopRecoveryCall,
) -> Result<
    LoopRecoveryIntervention,
    crate::agents::orchestrator_intervention_pipeline::InterventionError,
> {
    let params = bg_params(&core, &bg, mode.daemon_mode(), call);
    sb_rt::start(run_bg_loop_recovery(params, core)).await
}

/// `applyBgReflectionLoopRecovery`, and the end-turn route's same two steps.
pub(crate) async fn apply_bg_reflection_loop_recovery(
    agent_state: AgentState,
    core: HandlerCore,
    bg: BgHandlerContext,
    mode: CompletionMode,
    directive: BgLoopRecoveryDirective,
    default_continue_state: Option<AgentState>,
) -> HandlerResult {
    let recovery = run_recovery(
        core.clone(),
        bg.clone(),
        mode,
        LoopRecoveryCall {
            state: agent_state.clone(),
            kind: directive.kind,
            reason: directive.reason.clone(),
            gate: Some(directive.gate.clone()),
        },
    )
    .await?;
    apply_bg_loop_recovery_result(
        &recovery,
        &core,
        &bg,
        &agent_state,
        &directive,
        default_continue_state,
    )
}

/// `applyBgVerifierReplan`, and the end-turn route's verifier replan, which writes no journal
/// entry for it.
pub(crate) async fn apply_bg_verifier_replan(
    agent_state: AgentState,
    core: HandlerCore,
    bg: BgHandlerContext,
    mode: CompletionMode,
    summary: JsString,
    gate: JsString,
) -> HandlerResult {
    let recovery = run_recovery(
        core.clone(),
        bg.clone(),
        mode,
        LoopRecoveryCall {
            state: agent_state.clone(),
            kind: ControlLoopGateKind::VerifierReplan,
            reason: summary.clone(),
            gate: Some(gate.clone()),
        },
    )
    .await?;
    if let Some(blocked) = blocked_by(&recovery) {
        return Ok(blocked);
    }
    if mode.is_reflection() {
        let reason = recovery.summary.clone().unwrap_or_else(|| summary.clone());
        core.execution_journal
            .borrow_mut()
            .begin_replan(&agent_state, &reason);
    }
    record(
        &core,
        Outcome {
            phase: mode.phase(&agent_state),
            status: PhaseOutcomeStatus::Replanned,
            reason: summary.clone(),
            awaits_owner: None,
            state: &agent_state,
            verifier_decision: Some(VerifierDecision::Replan),
            failure_reason: Some(&summary),
        },
    )?;
    let new_state = transition_to_verifier_replan(&agent_state, core.response_text.as_ref())?;
    push(&core, recovery.gate.as_ref().unwrap_or(&gate));
    if recovery.action == LoopRecoveryAction::Replan {
        emit(
            &core,
            &bg,
            TaskProgressKind::LoopRecovery,
            "Loop recovery requested a replan after repeated verifier feedback.",
        )?;
    } else {
        emit(
            &core,
            &bg,
            TaskProgressKind::Replanning,
            "Verifier pipeline requested a replan",
        )?;
    }
    Ok(LoopAction::Continue { new_state })
}
