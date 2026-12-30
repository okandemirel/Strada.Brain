//! A reflecting turn: the parse of its decision and the four reflection handlers.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::agent_state::{AgentPhase, transition_phase};
use sb_contracts::agents::providers::provider_core_interface::{ProviderResponse, StopReason};
use sb_js::json::Value;
use sb_kernel::agent_core::runner::agent_runner::RunnerMode;
use sb_rt::start;
use sb_session::agents::message;
use sb_session::agents::orchestrator_session_manager_task_turn::push_system_turn;
use sb_turn::agents::orchestrator_loop_utils::process_reflection_preamble;
use sb_turn::agents::orchestrator_reflection_handler::decisions::{
    handle_bg_reflection_continue, handle_bg_reflection_done, handle_bg_reflection_replan,
    handle_interactive_reflection_continue, handle_interactive_reflection_done,
    handle_interactive_reflection_replan,
};
use sb_turn::agents::orchestrator_reflection_handler::types::{
    ActionStatus, InteractiveReflectionContext, LoopAction,
};
use sb_turn::agents::orchestrator_runtime_utils::ReflectionDecision as ParsedDecision;
use sb_verify::agents::autonomy::verifier_pipeline_unverifiable::take_unverified_notice;

use super::boundary::settle_visible_boundary;
use super::context::{
    build_bg_reflection_context, build_reflection_core_context, interactive_reflection_context,
};
use super::end_turn::pending_write_rejection;
use crate::agent_core::engine::engine_deps::{EngineRunContext, ToolExecutionMode};
use crate::agent_core::engine::reflection::{ReactiveDecomposition, ReflectionDeps};
use crate::agent_core::runner::orchestrator_port::{
    DispatchReflectionParams, ParseReflectionDecisionParams, ParsedReflectionDecision,
    ReflectionDecision, ReflectionDispatchResult,
};
use crate::error::intervention_error;

/// The model's reflection preamble as `{decision, wasOverride}`, recorded into the journal and
/// the learning metrics.
#[allow(clippy::await_holding_refcell_ref)]
pub async fn port_parse_reflection_decision(
    params: ParseReflectionDecisionParams,
    run_ctx: Rc<EngineRunContext>,
) -> Result<ParsedReflectionDecision, AppError> {
    let ctx = Rc::clone(&run_ctx);
    let parsed = start(async move {
        // The background and delegated loops tag override warnings "(bg)".
        let label = (ctx.tool_exec_mode != ToolExecutionMode::Interactive).then_some("bg");
        // Nothing else reads the journal while the spine waits for this decision.
        let result = process_reflection_preamble(
            &params.agent_state,
            &mut ctx.execution_journal.borrow_mut(),
            Some(&params.response_text),
            label,
        )
        .await;
        result.map_err(|e| AppError::new(e.to_string()))
    })
    .await?;
    Ok(ParsedReflectionDecision {
        decision: match parsed.decision {
            ParsedDecision::Continue => ReflectionDecision::Continue,
            ParsedDecision::Replan => ReflectionDecision::Replan,
            ParsedDecision::Done => ReflectionDecision::Done,
            ParsedDecision::DoneWithSuggestions => ReflectionDecision::DoneWithSuggestions,
        },
        was_override: parsed.was_override,
    })
}

fn done_reason(status: Option<ActionStatus>, fallback: &str) -> String {
    status.map_or_else(|| fallback.to_owned(), |s| s.as_str().to_owned())
}

/// Composes the four reflection handlers on (mode, decision) and adapts their action to the flat
/// result.
pub async fn port_dispatch_reflection(
    deps: Rc<dyn ReflectionDeps>,
    params: DispatchReflectionParams,
    run_ctx: Rc<EngineRunContext>,
) -> Result<ReflectionDispatchResult, AppError> {
    let chat_id = params.chat_id.clone();
    // A write rejected while executing can end a run on a low-signal DONE here too.
    let write_rejection = pending_write_rejection(&deps, &run_ctx, Some(&params.response_text))?;
    let transcript_length_before = deps
        .session_manager()
        .get_visible_transcript(&run_ctx.session)
        .len();
    if let Some(text) = write_rejection.filter(|t| !t.is_empty()) {
        start(settle_visible_boundary(
            Rc::clone(&deps),
            params.mode,
            chat_id,
            run_ctx.session.clone(),
            Some(text),
            transcript_length_before,
            None,
        ))
        .await?;
        return Ok(ReflectionDispatchResult {
            agent_state: params.agent_state,
            terminal: true,
            reason: Some("self-managed-write-rejected".to_owned()),
            awaits_answer: false,
            extend_requested: false,
        });
    }
    let core = build_reflection_core_context(
        &deps,
        &run_ctx,
        Some(params.response_text.clone()),
        params.run_scope.clone(),
    )?;
    let is_done = matches!(
        params.decision,
        ReflectionDecision::Done | ReflectionDecision::DoneWithSuggestions
    );

    let action = if params.mode == RunnerMode::Interactive {
        let ctx = InteractiveReflectionContext {
            core,
            interactive: interactive_reflection_context(&deps, &run_ctx),
        };
        if is_done {
            start(handle_interactive_reflection_done(
                params.agent_state.clone(),
                ctx,
            ))
            .await
            .map_err(intervention_error)?
        } else if params.decision == ReflectionDecision::Replan {
            let action = handle_interactive_reflection_replan(&params.agent_state, &ctx)
                .map_err(intervention_error)?;
            // The interactive REPLAN continues through a reactive goal decomposition.
            if let LoopAction::Continue { new_state } = &action {
                let decomposition = ReactiveDecomposition {
                    // The scope the proactive decomposition set the goal tree under.
                    conversation_scope: run_ctx
                        .conversation_scope
                        .clone()
                        .unwrap_or_else(|| chat_id.clone()),
                    chat_id: chat_id.clone(),
                    session: run_ctx.session.clone(),
                    response_text: params.response_text.clone(),
                    on_usage: run_ctx.on_usage.clone(),
                };
                start(deps.run_reactive_goal_decomposition(decomposition)).await?;
                let replan_state = transition_phase(new_state, AgentPhase::Replanning)
                    .map_err(|e| AppError::new(e.to_string()))?;
                let messages = &mut run_ctx.session.borrow_mut().messages;
                if !params.response_text.is_empty() {
                    messages.push(message::assistant(Value::String(
                        params.response_text.clone(),
                    )));
                }
                push_system_turn(messages, Value::String("Please create a new plan.".into()));
                return Ok(ReflectionDispatchResult {
                    agent_state: replan_state,
                    terminal: false,
                    reason: None,
                    awaits_answer: false,
                    extend_requested: true,
                });
            }
            action
        } else {
            // A reflecting turn's tool calls are not run: the response carries none.
            start(handle_interactive_reflection_continue(
                params.agent_state.clone(),
                ctx,
                ProviderResponse {
                    text: params.response_text.clone(),
                    tool_calls: Vec::new(),
                    stop_reason: StopReason::EndTurn,
                    usage: None,
                    served_by: None,
                    meta: None,
                    auxiliary_usage: None,
                },
            ))
            .await
            .map_err(intervention_error)?
        }
    } else {
        let ctx = build_bg_reflection_context(&deps, core, &run_ctx, params.agent_state.iteration)?;
        if is_done {
            start(handle_bg_reflection_done(params.agent_state.clone(), ctx))
                .await
                .map_err(intervention_error)?
        } else if params.decision == ReflectionDecision::Replan {
            handle_bg_reflection_replan(&params.agent_state, &ctx).map_err(intervention_error)?
        } else {
            start(handle_bg_reflection_continue(
                params.agent_state.clone(),
                ctx,
            ))
            .await
            .map_err(intervention_error)?
        }
    };

    match action {
        // Out of a DONE dispatch this is an intervention that extended the run.
        LoopAction::Continue { new_state } => Ok(ReflectionDispatchResult {
            agent_state: new_state,
            terminal: false,
            reason: None,
            awaits_answer: false,
            extend_requested: true,
        }),
        LoopAction::Done {
            visible_text,
            new_state,
            status,
            awaits_answer,
        } => {
            let notice = take_unverified_notice(&chat_id, run_ctx.task_started_at_ms);
            start(settle_visible_boundary(
                deps,
                params.mode,
                chat_id,
                run_ctx.session.clone(),
                Some(visible_text),
                transcript_length_before,
                notice,
            ))
            .await?;
            Ok(ReflectionDispatchResult {
                agent_state: new_state,
                terminal: true,
                reason: Some(done_reason(status, "done")),
                awaits_answer: awaits_answer == Some(true),
                extend_requested: false,
            })
        }
        LoopAction::Blocked {
            visible_text,
            status,
            awaits_answer,
        } => {
            let (_, marked) = start(settle_visible_boundary(
                deps,
                params.mode,
                chat_id,
                run_ctx.session.clone(),
                Some(visible_text),
                transcript_length_before,
                None,
            ))
            .await?;
            let mut agent_state = params.agent_state;
            if marked {
                agent_state.loop_detection_blocked = true;
            }
            Ok(ReflectionDispatchResult {
                agent_state,
                terminal: true,
                reason: Some(done_reason(status, "blocked")),
                awaits_answer: awaits_answer == Some(true),
                extend_requested: false,
            })
        }
    }
}
