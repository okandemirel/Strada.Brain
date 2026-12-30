//! An end-turn response: the write-rejection check, then the end-turn handlers.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_kernel::agent_core::runner::agent_runner::RunnerMode;
use sb_rt::start;
use sb_turn::agents::orchestrator_end_turn_handler::{
    handle_bg_end_turn, handle_interactive_end_turn,
};
use sb_turn::agents::orchestrator_reflection_handler::types::{ActionStatus, LoopAction};
use sb_verify::agents::autonomy::verifier_pipeline_unverifiable::take_unverified_notice;

use super::boundary::settle_visible_boundary;
use super::context::{
    build_bg_end_turn_context, build_interactive_end_turn_context, build_reflection_core_context,
};
use crate::agent_core::engine::engine_deps::EngineRunContext;
use crate::agent_core::engine::reflection::ReflectionDeps;
use crate::agent_core::runner::orchestrator_port::{
    DispatchEndTurnParams, EndTurnDispatchResult, UnfinishedStatus,
};
use crate::error::{intervention_error, session_error};

/// The self-managed write rejection a low-signal ack would leave unsaid. Which tools can write
/// comes from the clarification context: only an explicit `readOnly: false` counts.
pub(super) fn pending_write_rejection(
    deps: &Rc<dyn ReflectionDeps>,
    run_ctx: &EngineRunContext,
    draft: Option<&JsString>,
) -> Result<Option<JsString>, AppError> {
    let metadata = deps.get_clarification_context()?.tool_metadata_by_name;
    let write_capable = |name: &str| metadata.get(name) == Some(&Some(false));
    deps.session_manager()
        .get_pending_self_managed_write_rejection_visible_text(
            &run_ctx.session,
            draft,
            Some(&write_capable),
        )
        .map_err(session_error)
}

/// "blocked" is a terminal status for background runs only: the person at the keyboard read the
/// interactive block.
fn blocked_terminal(mode: RunnerMode) -> Option<UnfinishedStatus> {
    (mode != RunnerMode::Interactive).then_some(UnfinishedStatus::Blocked)
}

pub async fn port_dispatch_end_turn(
    deps: Rc<dyn ReflectionDeps>,
    params: DispatchEndTurnParams,
    run_ctx: Rc<EngineRunContext>,
) -> Result<EndTurnDispatchResult, AppError> {
    let chat_id = params.chat_id.clone();
    let write_rejection = pending_write_rejection(&deps, &run_ctx, Some(&params.response_text))?;
    let transcript_length_before = deps
        .session_manager()
        .get_visible_transcript(&run_ctx.session)
        .len();
    if let Some(text) = write_rejection.filter(|t| !t.is_empty()) {
        let (safe, _) = start(settle_visible_boundary(
            Rc::clone(&deps),
            params.mode,
            chat_id,
            run_ctx.session.clone(),
            Some(text),
            transcript_length_before,
            None,
        ))
        .await?;
        // An empty "done" after a rejected write is not a delivery.
        return Ok(EndTurnDispatchResult {
            agent_state: params.agent_state,
            final_text: safe,
            continue_run: false,
            terminal_status: blocked_terminal(params.mode),
            awaits_answer: false,
        });
    }
    let core = build_reflection_core_context(
        &deps,
        &run_ctx,
        Some(params.response_text.clone()),
        params.run_scope.clone(),
    )?;
    let action = if params.mode == RunnerMode::Interactive {
        let ctx = build_interactive_end_turn_context(&deps, core, &run_ctx);
        start(handle_interactive_end_turn(params.agent_state.clone(), ctx))
            .await
            .map_err(intervention_error)?
    } else {
        let ctx = build_bg_end_turn_context(&deps, core, &run_ctx, params.agent_state.iteration)?;
        start(handle_bg_end_turn(params.agent_state.clone(), ctx))
            .await
            .map_err(intervention_error)?
    };

    match action {
        LoopAction::Done {
            visible_text,
            new_state,
            status,
            awaits_answer,
        } => {
            let notice = take_unverified_notice(&chat_id, run_ctx.task_started_at_ms);
            let (safe, _) = start(settle_visible_boundary(
                deps,
                params.mode,
                chat_id,
                run_ctx.session.clone(),
                Some(visible_text),
                transcript_length_before,
                notice,
            ))
            .await?;
            // A failed or blocked settlement must not read as the run's default "completed".
            let (terminal_status, awaits_answer) = match status {
                Some(ActionStatus::Failed) => (Some(UnfinishedStatus::Failed), false),
                Some(ActionStatus::Blocked) => {
                    (blocked_terminal(params.mode), awaits_answer == Some(true))
                }
                _ => (None, false),
            };
            Ok(EndTurnDispatchResult {
                agent_state: new_state,
                final_text: safe,
                continue_run: false,
                terminal_status,
                awaits_answer,
            })
        }
        LoopAction::Blocked { visible_text, .. } => {
            let (safe, marked) = start(settle_visible_boundary(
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
            Ok(EndTurnDispatchResult {
                agent_state,
                final_text: safe,
                continue_run: false,
                terminal_status: blocked_terminal(params.mode),
                awaits_answer: false,
            })
        }
        // The handler already pushed its gate onto the session: keep going.
        LoopAction::Continue { new_state } => Ok(EndTurnDispatchResult {
            agent_state: new_state,
            final_text: JsString::new(),
            continue_run: true,
            terminal_status: None,
            awaits_answer: false,
        }),
    }
}
