//! The six DONE, REPLAN and CONTINUE handlers, and the interactive completion sequence the
//! end-turn handler shares.

use std::future::Future;

use sb_contracts::agent_core::routing::routing_types::{PhaseOutcomeStatus, VerifierDecision};
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::providers::provider_core_interface::ProviderResponse;
use sb_js::JsString;
use sb_log::{Meta, get_logger};
use sb_prompt::agents::orchestrator_text_utils::language::detect_language_from_text;
use sb_values::agents::resilience_messages::{MessageKey, get_resilience_message};
use sb_verify::agents::autonomy::control_loop_tracker::ControlLoopGateKind;
use sb_verify::agents::autonomy::failure_settlement::settle_failure_report;
use sb_verify::agents::autonomy::verifier_pipeline::is_terminal_failure_report;
use sb_verify::agents::autonomy::visibility_boundary::{
    InteractionBoundaryDecision, InteractionBoundaryDecisionKind,
};
use sb_verify::agents::not_delivered_report::not_delivered_report;

use super::finish::{Completion, complete_bg_done};
use super::gates::{Evaluation, evaluate_bg_completion};
use super::recovery::{
    BgLoopRecoveryDirective, PLEASE_CONTINUE, REPLAN_REQUESTED, apply_bg_loop_recovery_result,
    apply_bg_reflection_loop_recovery, apply_bg_verifier_replan, blocked_by, non_empty,
    replan_gate, run_recovery,
};
use super::types::{
    ActionStatus, BgHandlerContext, BgReflectionContext, HandlerCore, HandlerResult,
    InteractiveHandlerContext, InteractiveReflectionContext, LoopAction,
};
use crate::agents::orchestrator_clarification::ClarificationKind;
use crate::agents::orchestrator_end_turn_handler::end_turn::mode::CompletionMode;
use crate::agents::orchestrator_end_turn_handler::end_turn::outcome_recorder::{Outcome, record};
use crate::agents::orchestrator_intervention_pipeline::{
    DraftClarificationParams, ExecutionMode, InterventionError, LoopRecoveryAction,
    LoopRecoveryIntervention, VerifierInterventionKind, VerifierInterventionParams,
    VisibleDraftParams, resolve_draft_clarification_intervention, resolve_verifier_intervention,
    resolve_visible_draft_decision,
};
use crate::agents::orchestrator_loop_recovery_call::{
    LoopRecoveryCall, run_interactive_loop_recovery,
};
use crate::agents::orchestrator_loop_shared::{push_continuation_messages, waits_on_owner};
use crate::agents::orchestrator_loop_utils::{
    apply_reflection_continuation, handle_replan_decision, handle_verifier_replan,
};
use crate::agents::orchestrator_phase_telemetry::transition_to_verifier_replan;
use crate::agents::orchestrator_runtime_utils::reflection::decision::should_surface_terminal_failure_from_reflection;

/// `return <promise>` in an async function: two turns more than the value.
async fn returned(work: impl Future<Output = HandlerResult> + 'static) -> HandlerResult {
    let task = sb_rt::start(work);
    sb_rt::yield_now().await;
    task.await
}

fn push(core: &HandlerCore, gate: &JsString) {
    push_continuation_messages(
        core.response_text.as_ref(),
        &mut core.session.borrow_mut().messages,
        gate,
    );
}

/// What both background handlers do with an evaluated completion.
async fn settle_evaluation(
    evaluation: Evaluation,
    agent_state: AgentState,
    core: HandlerCore,
    bg: BgHandlerContext,
    default_continue_state: Option<AgentState>,
) -> HandlerResult {
    let mode = CompletionMode::Reflection;
    match evaluation {
        Evaluation::Blocked { visible_text } => Ok(LoopAction::Blocked {
            visible_text,
            status: None,
            awaits_answer: Some(true),
        }),
        Evaluation::Done {
            visible_text,
            status,
            approved,
            boundary_reason,
        } => {
            let completion = Completion {
                visible_text,
                status,
                approved,
                boundary_reason,
            };
            returned(complete_bg_done(agent_state, core, bg, mode, completion)).await
        }
        Evaluation::VerifierReplan { gate, summary } => {
            returned(apply_bg_verifier_replan(
                agent_state,
                core,
                bg,
                mode,
                summary,
                gate,
            ))
            .await
        }
        Evaluation::LoopRecovery { directive } => {
            returned(apply_bg_reflection_loop_recovery(
                agent_state,
                core,
                bg,
                mode,
                directive,
                default_continue_state,
            ))
            .await
        }
    }
}

async fn evaluate(
    agent_state: &AgentState,
    core: &HandlerCore,
    bg: &BgHandlerContext,
) -> Result<Evaluation, InterventionError> {
    sb_rt::start(evaluate_bg_completion(
        agent_state.clone(),
        core.clone(),
        bg.clone(),
        CompletionMode::Reflection,
        None,
    ))
    .await
}

pub async fn handle_bg_reflection_done(
    agent_state: AgentState,
    ctx: BgReflectionContext,
) -> HandlerResult {
    let BgReflectionContext { core, bg } = ctx;
    let evaluation = evaluate(&agent_state, &core, &bg).await?;
    settle_evaluation(evaluation, agent_state, core, bg, None).await
}

pub fn handle_bg_reflection_replan(
    agent_state: &AgentState,
    ctx: &BgReflectionContext,
) -> HandlerResult {
    let BgReflectionContext { core, bg } = ctx;
    let new_state = handle_replan_decision(
        agent_state,
        &mut core.execution_journal.borrow_mut(),
        core.response_text.as_ref(),
        true,
    )?;
    let reason = core
        .response_text
        .clone()
        .unwrap_or_else(|| "reflection requested a new plan".into());
    record(
        core,
        Outcome {
            phase: CompletionMode::Reflection.phase(&new_state),
            status: PhaseOutcomeStatus::Replanned,
            reason,
            awaits_owner: None,
            state: &new_state,
            verifier_decision: None,
            failure_reason: core.response_text.as_ref(),
        },
    )?;
    push(core, &"Please create a new plan.".into());
    super::recovery::emit(
        core,
        bg,
        sb_contracts::tasks::types::TaskProgressKind::Replanning,
        "Replanning: current approach needs adjustment",
    )?;
    Ok(LoopAction::Continue { new_state })
}

/// The reflecting turn's tool calls are not run, so it is handed none.
pub async fn handle_bg_reflection_continue(
    agent_state: AgentState,
    ctx: BgReflectionContext,
) -> HandlerResult {
    let BgReflectionContext { core, bg } = ctx;
    let new_state = apply_reflection_continuation(&agent_state, core.response_text.as_ref(), true)?;
    let cleaned_draft = crate::text::trim(
        &core
            .intervention_deps
            .strip_internal_decision_markers(&core.response_text.clone().unwrap_or_default()),
    );
    if !cleaned_draft.is_empty() {
        let evaluation = evaluate(&agent_state, &core, &bg).await?;
        return settle_evaluation(evaluation, agent_state, core, bg, Some(new_state)).await;
    }

    let recovery = run_recovery(
        core.clone(),
        bg.clone(),
        CompletionMode::Reflection,
        LoopRecoveryCall {
            state: agent_state.clone(),
            kind: ControlLoopGateKind::ReflectionContinue,
            reason: "Reflection requested continuation without tool execution.".into(),
            gate: Some(PLEASE_CONTINUE.into()),
        },
    )
    .await?;
    let directive = BgLoopRecoveryDirective {
        kind: ControlLoopGateKind::ReflectionContinue,
        reason: JsString::default(),
        gate: PLEASE_CONTINUE.into(),
        fallback_gate: PLEASE_CONTINUE.into(),
        replan_progress_message: "Loop recovery requested a replan after reflection continue.",
        default_progress_kind: sb_contracts::tasks::types::TaskProgressKind::Analysis,
        default_progress_message: "Reflection continued without tool execution",
    };
    apply_bg_loop_recovery_result(
        &recovery,
        &core,
        &bg,
        &agent_state,
        &directive,
        Some(new_state),
    )
}

async fn recover(
    core: &HandlerCore,
    interactive: &InteractiveHandlerContext,
    state: &AgentState,
    kind: ControlLoopGateKind,
    reason: JsString,
    gate: JsString,
) -> Result<Option<LoopRecoveryIntervention>, InterventionError> {
    sb_rt::start(run_interactive_loop_recovery(
        core.clone(),
        interactive.control_loop_tracker.clone(),
        interactive.progress_assessment_enabled,
        LoopRecoveryCall {
            state: state.clone(),
            kind,
            reason,
            gate: Some(gate),
        },
    ))
    .await
}

/// The state a replan an interactive recovery asked for goes on with, its gate pushed.
fn replan_after_recovery(
    mode: CompletionMode,
    core: &HandlerCore,
    agent_state: &AgentState,
    gate: &JsString,
    reason: &JsString,
) -> Result<AgentState, InterventionError> {
    push(core, gate);
    let response = core.response_text.as_ref();
    Ok(if mode.is_reflection() {
        handle_verifier_replan(
            agent_state,
            &mut core.execution_journal.borrow_mut(),
            response,
            reason,
            None,
        )?
    } else {
        transition_to_verifier_replan(agent_state, response)?
    })
}

/// The blocked and replan answers of an interactive recovery; `None` to go on by default.
fn recovery_answer(
    mode: CompletionMode,
    core: &HandlerCore,
    agent_state: &AgentState,
    recovery: Option<&LoopRecoveryIntervention>,
    fallback_reason: &JsString,
) -> Result<Option<LoopAction>, InterventionError> {
    let Some(recovery) = recovery else {
        return Ok(None);
    };
    if let Some(blocked) = blocked_by(recovery) {
        return Ok(Some(blocked));
    }
    let Some(gate) = replan_gate(recovery) else {
        return Ok(None);
    };
    let reason = recovery.summary.as_ref().unwrap_or(fallback_reason);
    let new_state = replan_after_recovery(mode, core, agent_state, gate, reason)?;
    Ok(Some(LoopAction::Continue { new_state }))
}

/// The gate a recovery handed back, or the one the handler came with.
fn gate_or<'a>(
    recovery: Option<&'a LoopRecoveryIntervention>,
    fallback: &'a JsString,
) -> &'a JsString {
    recovery.and_then(|r| r.gate.as_ref()).unwrap_or(fallback)
}

/// The state an interactive turn that goes on by itself keeps.
fn continued_state(
    mode: CompletionMode,
    core: &HandlerCore,
    agent_state: &AgentState,
) -> Result<AgentState, InterventionError> {
    Ok(if mode.is_reflection() {
        apply_reflection_continuation(agent_state, core.response_text.as_ref(), false)?
    } else {
        agent_state.clone()
    })
}

fn log_debug(message: &str, chat_id: &str) -> Result<(), InterventionError> {
    let mut meta = Meta::new();
    meta.insert("chatId", chat_id);
    get_logger()?.debug(message, Some(meta))?;
    Ok(())
}

fn visible_draft_params(
    core: &HandlerCore,
    interactive: &InteractiveHandlerContext,
    state: &AgentState,
    terminal_failure_reported: bool,
) -> VisibleDraftParams {
    VisibleDraftParams {
        chat_id: core.chat_id.clone(),
        identity_key: core.identity_key.clone(),
        prompt: core.prompt.clone(),
        draft: core.response_text.clone().unwrap_or_default(),
        agent_state: state.clone(),
        strategy: (*core.execution_strategy).clone(),
        system_prompt: interactive.system_prompt.clone(),
        self_verification: std::rc::Rc::clone(&core.self_verification),
        task_started_at_ms: core.task_started_at_ms,
        available_tool_names: core.current_tool_names.clone(),
        terminal_failure_reported,
        usage_handler: core.usage_handler.clone(),
    }
}

/// `handleInteractiveReflectionDone`, and `handleInteractiveEndTurn` up to its empty response.
/// `None` is that case: an end-turn without a response reaches no visibility decision.
pub(crate) async fn complete_interactive(
    agent_state: &AgentState,
    core: &HandlerCore,
    interactive: &InteractiveHandlerContext,
    mode: CompletionMode,
) -> Result<Option<LoopAction>, InterventionError> {
    let touched_files = core.self_verification.borrow().get_state().touched_files;
    let clarification = sb_rt::start(resolve_draft_clarification_intervention(
        DraftClarificationParams {
            chat_id: core.chat_id.clone(),
            identity_key: core.identity_key.clone(),
            prompt: core.prompt.clone(),
            draft: core.response_text.clone().unwrap_or_default(),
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
        let recovery = recover(
            core,
            interactive,
            agent_state,
            ControlLoopGateKind::ClarificationInternalContinue,
            "Clarification review kept the task internal.".into(),
            gate.clone(),
        )
        .await?;
        if let Some(answer) = recovery_answer(
            mode,
            core,
            agent_state,
            recovery.as_ref(),
            &REPLAN_REQUESTED.into(),
        )? {
            return Ok(Some(answer));
        }
        let new_state = continued_state(mode, core, agent_state)?;
        push(core, gate_or(recovery.as_ref(), gate));
        return Ok(Some(LoopAction::Continue { new_state }));
    }
    if matches!(
        clarification.kind,
        ClarificationKind::AskUser | ClarificationKind::Blocked
    ) && let Some(message) = non_empty(clarification.message.as_ref())
    {
        return Ok(Some(LoopAction::Done {
            visible_text: message.clone(),
            new_state: agent_state.clone(),
            status: Some(ActionStatus::Blocked),
            awaits_answer: None,
        }));
    }

    let verifier = sb_rt::start(resolve_verifier_intervention(
        VerifierInterventionParams {
            chat_id: core.chat_id.clone(),
            identity_key: core.identity_key.clone(),
            execution_mode: ExecutionMode::Interactive,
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
    if mode.is_reflection() {
        core.execution_journal
            .borrow_mut()
            .record_verifier_result(&verifier.result);
    }
    let summary = JsString::from(verifier.result.summary.as_str());
    let verifier_gate = non_empty(verifier.gate.as_ref());

    if verifier.kind == VerifierInterventionKind::Continue
        && let Some(gate) = verifier_gate
    {
        let recovery = recover(
            core,
            interactive,
            agent_state,
            ControlLoopGateKind::VerifierContinue,
            summary.clone(),
            gate.clone(),
        )
        .await?;
        let new_state = continued_state(mode, core, agent_state)?;
        let action = recovery.as_ref().map(|r| r.action);
        let replan = action == Some(LoopRecoveryAction::Replan);
        let unavailable = recovery
            .as_ref()
            .and_then(|r| r.review_unavailable)
            .unwrap_or(false);
        let status = if replan && !unavailable {
            PhaseOutcomeStatus::Replanned
        } else if action == Some(LoopRecoveryAction::Blocked) {
            PhaseOutcomeStatus::Blocked
        } else {
            PhaseOutcomeStatus::Continued
        };
        record(
            core,
            Outcome {
                phase: mode.phase(agent_state),
                status,
                reason: summary.clone(),
                awaits_owner: None,
                state: if replan { &new_state } else { agent_state },
                verifier_decision: Some(if replan {
                    VerifierDecision::Replan
                } else {
                    VerifierDecision::Continue
                }),
                failure_reason: Some(&summary),
            },
        )?;
        if let Some(answer) = recovery_answer(mode, core, agent_state, recovery.as_ref(), &summary)?
        {
            return Ok(Some(answer));
        }
        push(core, gate_or(recovery.as_ref(), gate));
        if !mode.is_reflection() {
            log_debug("Verification gate triggered", &core.chat_id)?;
        }
        return Ok(Some(LoopAction::Continue { new_state }));
    }

    if verifier.kind == VerifierInterventionKind::Replan
        && let Some(gate) = verifier_gate
    {
        if mode.is_reflection() {
            core.execution_journal
                .borrow_mut()
                .begin_replan(agent_state, &summary);
        }
        record(
            core,
            Outcome {
                phase: mode.phase(agent_state),
                status: PhaseOutcomeStatus::Replanned,
                reason: summary.clone(),
                awaits_owner: None,
                state: agent_state,
                verifier_decision: Some(VerifierDecision::Replan),
                failure_reason: Some(&summary),
            },
        )?;
        let new_state = transition_to_verifier_replan(agent_state, core.response_text.as_ref())?;
        push(core, gate);
        if !mode.is_reflection() {
            log_debug("Verifier pipeline triggered replan", &core.chat_id)?;
        }
        return Ok(Some(LoopAction::Continue { new_state }));
    }

    if !mode.is_reflection() && non_empty(core.response_text.as_ref()).is_none() {
        return Ok(None);
    }

    let terminal_failure = is_terminal_failure_report(core.response_text.as_ref(), false)?;
    let decision = sb_rt::start(resolve_visible_draft_decision(
        visible_draft_params(core, interactive, agent_state, terminal_failure),
        std::rc::Rc::clone(&core.intervention_deps),
    ))
    .await?;
    let decision = settle_failure_report(&verifier.result, core.response_text.as_ref(), decision)?;

    if decision.kind == InteractionBoundaryDecisionKind::InternalContinue
        && let Some(gate) = decision.gate.as_deref().filter(|g| !g.is_empty())
    {
        let gate = JsString::from(gate);
        let reason = JsString::from(decision.reason.as_str());
        let recovery = recover(
            core,
            interactive,
            agent_state,
            ControlLoopGateKind::VisibilityInternalContinue,
            reason.clone(),
            gate.clone(),
        )
        .await?;
        if let Some(answer) = recovery_answer(mode, core, agent_state, recovery.as_ref(), &reason)?
        {
            return Ok(Some(answer));
        }
        push(core, gate_or(recovery.as_ref(), &gate));
        let new_state = continued_state(mode, core, agent_state)?;
        return Ok(Some(LoopAction::Continue { new_state }));
    }

    settle_decision(agent_state, core, mode, decision).map(Some)
}

/// The boundary kinds that stop an interactive turn, the not-delivered answer and the approval.
fn settle_decision(
    agent_state: &AgentState,
    core: &HandlerCore,
    mode: CompletionMode,
    decision: InteractionBoundaryDecision,
) -> HandlerResult {
    use InteractionBoundaryDecisionKind as Kind;
    let reason = JsString::from(decision.reason.as_str());
    let phase = mode.phase(agent_state);
    let outcome = |status, reason: JsString, awaits_owner, failure_reason: Option<&JsString>| {
        record(
            core,
            Outcome {
                phase,
                status,
                reason,
                awaits_owner,
                state: agent_state,
                verifier_decision: Some(VerifierDecision::Approve),
                failure_reason,
            },
        )
    };
    let done = |visible_text, status| LoopAction::Done {
        visible_text,
        new_state: agent_state.clone(),
        status,
        awaits_answer: None,
    };

    if matches!(
        decision.kind,
        Kind::PlanReview | Kind::Blocked | Kind::AskUser | Kind::TerminalFailure
    ) && let Some(visible) = non_empty(decision.visible_text.as_ref())
    {
        let failed = decision.kind == Kind::TerminalFailure;
        let (status, action_status) = if failed {
            (PhaseOutcomeStatus::Failed, ActionStatus::Failed)
        } else {
            (PhaseOutcomeStatus::Blocked, ActionStatus::Blocked)
        };
        outcome(
            status,
            reason.clone(),
            Some(!failed),
            failed.then_some(&reason),
        )?;
        return Ok(done(visible.clone(), Some(action_status)));
    }

    let final_text = decision
        .visible_text
        .as_ref()
        .map(crate::text::trim)
        .unwrap_or_default();
    if let Some(report) = not_delivered_report(&core.strada_conformance, &final_text)? {
        let missing = JsString::from(report.reason.as_str());
        outcome(
            PhaseOutcomeStatus::Blocked,
            missing.clone(),
            None,
            Some(&missing),
        )?;
        return Ok(done(report.text, Some(ActionStatus::Blocked)));
    }
    outcome(PhaseOutcomeStatus::Approved, reason, None, None)?;
    Ok(done(final_text, None))
}

pub async fn handle_interactive_reflection_done(
    agent_state: AgentState,
    ctx: InteractiveReflectionContext,
) -> HandlerResult {
    let action = complete_interactive(
        &agent_state,
        &ctx.core,
        &ctx.interactive,
        CompletionMode::Reflection,
    )
    .await?;
    // Only an end-turn answers nothing here.
    Ok(action.unwrap_or(LoopAction::Continue {
        new_state: agent_state,
    }))
}

/// State transition only. The caller pushes messages and records telemetry after goal
/// decomposition.
pub fn handle_interactive_reflection_replan(
    agent_state: &AgentState,
    ctx: &InteractiveReflectionContext,
) -> HandlerResult {
    let new_state = handle_replan_decision(
        agent_state,
        &mut ctx.core.execution_journal.borrow_mut(),
        ctx.core.response_text.as_ref(),
        false,
    )?;
    Ok(LoopAction::Continue { new_state })
}

/// The reflecting turn's tool calls are not run: `response` is handed none.
pub async fn handle_interactive_reflection_continue(
    agent_state: AgentState,
    ctx: InteractiveReflectionContext,
    response: ProviderResponse,
) -> HandlerResult {
    let InteractiveReflectionContext { core, interactive } = ctx;
    let new_state = apply_reflection_continuation(&agent_state, core.response_text.as_ref(), true)?;

    if should_surface_terminal_failure_from_reflection(&response)? {
        let decision = sb_rt::start(resolve_visible_draft_decision(
            visible_draft_params(&core, &interactive, &new_state, true),
            std::rc::Rc::clone(&core.intervention_deps),
        ))
        .await?;
        if decision.kind == InteractionBoundaryDecisionKind::InternalContinue
            && let Some(gate) = decision.gate.as_deref().filter(|g| !g.is_empty())
        {
            push(&core, &gate.into());
            return Ok(LoopAction::Continue { new_state });
        }
        // The model reported a terminal failure: the run settles failed, or blocked for a gate
        // that waits on the user, and an empty boundary text still answers the turn.
        let blocked = waits_on_owner(decision.kind.as_str());
        let reason = JsString::from(decision.reason.as_str());
        record(
            &core,
            Outcome {
                phase: CompletionMode::Reflection.phase(&new_state),
                status: if blocked {
                    PhaseOutcomeStatus::Blocked
                } else {
                    PhaseOutcomeStatus::Failed
                },
                reason: reason.clone(),
                awaits_owner: Some(blocked),
                state: &new_state,
                verifier_decision: Some(VerifierDecision::Approve),
                failure_reason: (!blocked).then_some(&reason),
            },
        )?;
        let visible = decision
            .visible_text
            .as_ref()
            .map(crate::text::trim)
            .filter(|t| !t.is_empty());
        let visible_text = match visible {
            Some(text) => text,
            None => {
                let language = detect_language_from_text(&core.prompt)?.unwrap_or("en");
                get_resilience_message(MessageKey::TaskStuck, language, None)?
            }
        };
        return Ok(LoopAction::Done {
            visible_text,
            new_state,
            status: Some(if blocked {
                ActionStatus::Blocked
            } else {
                ActionStatus::Failed
            }),
            awaits_answer: None,
        });
    }

    let recovery = recover(
        &core,
        &interactive,
        &agent_state,
        ControlLoopGateKind::ReflectionContinue,
        "Reflection requested continuation without tool execution.".into(),
        PLEASE_CONTINUE.into(),
    )
    .await?;
    if let Some(answer) = recovery_answer(
        CompletionMode::Reflection,
        &core,
        &agent_state,
        recovery.as_ref(),
        &REPLAN_REQUESTED.into(),
    )? {
        return Ok(answer);
    }
    push(&core, gate_or(recovery.as_ref(), &PLEASE_CONTINUE.into()));
    Ok(LoopAction::Continue { new_state })
}
