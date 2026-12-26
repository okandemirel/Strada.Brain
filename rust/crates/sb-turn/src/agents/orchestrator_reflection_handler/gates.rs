//! `evaluateBgReflectionCompletion`, and the end-turn route's run of the same sequence: the
//! clarification, visibility and verifier gates a background answer passes before it is final.

use sb_contracts::agent_core::routing::routing_types::{PhaseOutcomeStatus, VerifierDecision};
use sb_contracts::agents::agent_state::AgentState;
use sb_js::JsString;
use sb_prompt::agents::orchestrator_text_utils::response_contract::extract_exact_response_literal;
use sb_verify::agents::autonomy::failure_settlement::settle_failure_report;
use sb_verify::agents::autonomy::verifier_pipeline::is_terminal_failure_report;
use sb_verify::agents::autonomy::visibility_boundary::{
    InteractionBoundaryDecision, InteractionBoundaryDecisionKind,
};
use sb_verify::agents::prompt_targets::should_defer_raw_boundary_for_direct_target;

use super::recovery::BgLoopRecoveryDirective;
use super::types::{ActionStatus, BgHandlerContext, HandlerCore};
use crate::agents::orchestrator_clarification::{
    ClarificationKind, UserVisibleBoundaryParams, decide_user_visible_boundary,
};
use crate::agents::orchestrator_end_turn_handler::end_turn::mode::CompletionMode;
use crate::agents::orchestrator_end_turn_handler::end_turn::outcome_recorder::{Outcome, record};
use crate::agents::orchestrator_end_turn_handler::synthesis_routing::should_synthesize;
use crate::agents::orchestrator_intervention_pipeline::deps::SynthesisParams;
use crate::agents::orchestrator_intervention_pipeline::{
    DraftClarificationParams, ExecutionMode, InterventionError, VerifierInterventionKind,
    VerifierInterventionParams, resolve_draft_clarification_intervention,
    resolve_verifier_intervention,
};
use sb_contracts::agent_core::routing::routing_types::TaskClassification;

/// What the completion sequence came to.
#[derive(Clone)]
pub(crate) enum Evaluation {
    Done {
        visible_text: JsString,
        status: Option<ActionStatus>,
        /// `None` for the boundary on the raw draft, which carries no `approved`.
        approved: Option<bool>,
        /// The reason of a boundary raised on the synthesized text.
        boundary_reason: Option<String>,
    },
    /// The clarification review asks the person, or is blocked.
    Blocked {
        visible_text: JsString,
    },
    LoopRecovery {
        directive: BgLoopRecoveryDirective,
    },
    VerifierReplan {
        gate: JsString,
        summary: JsString,
    },
}

fn non_empty(text: Option<&JsString>) -> Option<&JsString> {
    text.filter(|t| !t.is_empty())
}

fn non_empty_gate(gate: Option<&str>) -> Option<JsString> {
    gate.filter(|g| !g.is_empty()).map(JsString::from)
}

/// `decideUserVisibleBoundary` over the handler's state.
fn boundary(
    core: &HandlerCore,
    bg: &BgHandlerContext,
    state: &AgentState,
    worker_draft: &JsString,
    visible_draft: Option<&JsString>,
    terminal_failure_reported: bool,
) -> Result<InteractionBoundaryDecision, InterventionError> {
    let clarification = (bg.get_clarification_context)()?;
    Ok(decide_user_visible_boundary(
        &clarification,
        &UserVisibleBoundaryParams {
            chat_id: &core.chat_id,
            prompt: &core.prompt,
            worker_draft,
            visible_draft,
            task: core.execution_strategy.task,
            state,
            self_verification: &core.self_verification.borrow(),
            task_started_at_ms: core.task_started_at_ms,
            available_tool_names: &core.current_tool_names,
            terminal_failure_reported,
        },
    )?)
}

/// A plan review or a terminal failure with text: what is surfaced, and how it settles. A
/// terminal failure is an honest "could not do it" and never settles as completed.
fn settled_boundary(
    bg: &BgHandlerContext,
    decision: &InteractionBoundaryDecision,
) -> Result<Option<(JsString, ActionStatus)>, InterventionError> {
    let status = match decision.kind {
        InteractionBoundaryDecisionKind::PlanReview => ActionStatus::Blocked,
        InteractionBoundaryDecisionKind::TerminalFailure => ActionStatus::Failed,
        _ => return Ok(None),
    };
    let Some(visible) = non_empty(decision.visible_text.as_ref()) else {
        return Ok(None);
    };
    let text = (bg.format_boundary_visible_text)(decision)?.unwrap_or_else(|| visible.clone());
    Ok(Some((text, status)))
}

/// Runs the sequence. The end-turn route calls it inline; `evaluateBgReflectionCompletion` is a
/// call of its own.
pub(crate) async fn evaluate_bg_completion(
    agent_state: AgentState,
    core: HandlerCore,
    bg: BgHandlerContext,
    mode: CompletionMode,
    task_classification: Option<TaskClassification>,
) -> Result<Evaluation, InterventionError> {
    let draft = core.response_text.clone().unwrap_or_default();
    let touched_files = core.self_verification.borrow().get_state().touched_files;
    let clarification = sb_rt::start(resolve_draft_clarification_intervention(
        DraftClarificationParams {
            chat_id: core.chat_id.clone(),
            identity_key: core.identity_key.clone(),
            prompt: core.prompt.clone(),
            draft: draft.clone(),
            state: agent_state.clone(),
            strategy: Some((*core.execution_strategy).clone()),
            touched_files: Some(touched_files),
            usage_handler: core.usage_handler.clone(),
        },
        std::rc::Rc::clone(&core.intervention_deps),
    ))
    .await?;

    if clarification.kind == ClarificationKind::Continue
        && let Some(gate) = non_empty(clarification.gate.as_ref())
    {
        return Ok(Evaluation::LoopRecovery {
            directive: BgLoopRecoveryDirective::clarification(gate.clone()),
        });
    }
    if matches!(
        clarification.kind,
        ClarificationKind::AskUser | ClarificationKind::Blocked
    ) && let Some(message) = non_empty(clarification.message.as_ref())
    {
        return Ok(Evaluation::Blocked {
            visible_text: message.clone(),
        });
    }

    let terminal_failure_detected = is_terminal_failure_report(core.response_text.as_ref(), false)?;
    let raw = boundary(
        &core,
        &bg,
        &agent_state,
        &draft,
        None,
        terminal_failure_detected,
    )?;

    if raw.kind == InteractionBoundaryDecisionKind::InternalContinue
        && let Some(gate) = non_empty_gate(raw.gate.as_deref())
    {
        let deferred = {
            let verification = core.self_verification.borrow().get_state();
            should_defer_raw_boundary_for_direct_target(
                &core.prompt,
                verification.touched_files.len(),
                verification.has_compilable_changes,
            )?
        };
        if !deferred {
            return Ok(Evaluation::LoopRecovery {
                directive: BgLoopRecoveryDirective::raw_boundary(gate),
            });
        }
    }

    if let Some((visible_text, status)) = settled_boundary(&bg, &raw)? {
        return Ok(Evaluation::Done {
            visible_text,
            status: Some(status),
            approved: None,
            boundary_reason: None,
        });
    }

    let verifier = sb_rt::start(resolve_verifier_intervention(
        VerifierInterventionParams {
            chat_id: core.chat_id.clone(),
            identity_key: core.identity_key.clone(),
            execution_mode: ExecutionMode::Background,
            prompt: core.prompt.clone(),
            state: agent_state.clone(),
            draft: core.response_text.clone(),
            self_verification: std::rc::Rc::clone(&core.self_verification),
            strada_conformance: std::rc::Rc::clone(&core.strada_conformance),
            strategy: (*core.execution_strategy).clone(),
            task_started_at_ms: core.task_started_at_ms,
            available_tool_names: Some(core.current_tool_names.clone()),
            usage_handler: core.usage_handler.clone(),
        },
        std::rc::Rc::clone(&core.intervention_deps),
    ))
    .await?;

    if let Some(collector) = &bg.worker_collector {
        let mut collector = collector.borrow_mut();
        collector.verifier_result = Some(verifier.result.clone());
        collector.verifier_summary = Some(verifier.summary.clone());
    }
    core.execution_journal
        .borrow_mut()
        .record_verifier_result_as(&verifier.result, &verifier.summary);

    let summary = verifier.summary.clone();
    let verifier_gate = non_empty(verifier.gate.as_ref());
    if verifier.kind == VerifierInterventionKind::Continue
        && let Some(gate) = verifier_gate
    {
        record(
            &core,
            Outcome {
                phase: mode.phase(&agent_state),
                status: PhaseOutcomeStatus::Continued,
                reason: summary.clone(),
                awaits_owner: None,
                state: &agent_state,
                verifier_decision: Some(VerifierDecision::Continue),
                failure_reason: Some(&summary),
            },
        )?;
        return Ok(Evaluation::LoopRecovery {
            directive: BgLoopRecoveryDirective::verifier_continue(summary, gate.clone()),
        });
    }
    if verifier.kind == VerifierInterventionKind::Replan
        && let Some(gate) = verifier_gate
    {
        return Ok(Evaluation::VerifierReplan {
            gate: gate.clone(),
            summary,
        });
    }

    // The end-turn route leaves a response that is already user-facing as it is. Synthesis
    // applies the exact-output contract, so the bypass does too.
    let needs_synthesis = match mode {
        CompletionMode::Reflection => true,
        CompletionMode::EndTurn { .. } => {
            should_synthesize(&draft, &agent_state, task_classification)?
        }
    };
    let final_text = if needs_synthesis {
        sb_rt::start((bg.synthesize_user_facing_response)(SynthesisParams {
            chat_id: core.chat_id.clone(),
            identity_key: core.identity_key.clone(),
            prompt: core.prompt.clone(),
            draft: draft.clone(),
            agent_state: agent_state.clone(),
            strategy: (*core.execution_strategy).clone(),
            system_prompt: bg.system_prompt.clone(),
            usage_handler: core.usage_handler.clone(),
        }))
        .await?
    } else {
        extract_exact_response_literal(&core.prompt)?.unwrap_or_else(|| draft.clone())
    };

    let second = boundary(
        &core,
        &bg,
        &agent_state,
        &draft,
        Some(&final_text),
        terminal_failure_detected,
    )?;
    let settled = settle_failure_report(&verifier.result, core.response_text.as_ref(), second)?;

    if settled.kind == InteractionBoundaryDecisionKind::InternalContinue
        && let Some(gate) = non_empty_gate(settled.gate.as_deref())
    {
        return Ok(Evaluation::LoopRecovery {
            directive: BgLoopRecoveryDirective::rejected_draft(gate),
        });
    }
    // The boundary on the synthesized text maps as the one on the raw draft does.
    if let Some((visible_text, status)) = settled_boundary(&bg, &settled)? {
        return Ok(Evaluation::Done {
            visible_text,
            status: Some(status),
            approved: Some(false),
            boundary_reason: Some(settled.reason),
        });
    }

    Ok(Evaluation::Done {
        visible_text: settled.visible_text.unwrap_or(final_text),
        status: None,
        approved: Some(true),
        boundary_reason: None,
    })
}
