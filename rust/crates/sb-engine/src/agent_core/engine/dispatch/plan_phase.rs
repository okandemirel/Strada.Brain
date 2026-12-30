//! The plan phase: the interactive goal hand-off and plan-review gate, else the auto-transition.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState};
use sb_contracts::agents::providers::provider_core_interface::{ConversationMessage, UserContent};
use sb_contracts::goals::types::{build_goal_tree_from_block, parse_goal_block};
use sb_contracts::traits::{TaskControlSubmitOptions, TaskControlSubmitOptionsUserContent};
use sb_js::JsString;
use sb_js::json::Value;
use sb_kernel::agent_core::runner::agent_runner::RunnerMode;
use sb_prompt::agents::orchestrator_text_utils::response_contract::apply_visible_response_contract;
use sb_rt::start;
use sb_session::agents::message::{property, to_contract, user};
use sb_turn::agents::orchestrator_loop_utils::handle_plan_phase_transition;
use sb_turn::agents::orchestrator_write_gate::{
    inherit_write_hold, note_waiting_person, waiting_person_of,
};
use sb_values::agents::orchestrator_supervisor_routing::strip_internal_decision_markers;
use sb_verify::agents::autonomy::completion_review::{
    draft_looks_like_internal_plan_artifact, user_explicitly_asked_for_plan,
};

use crate::agent_core::engine::engine_deps::{EngineRunContext, ToolExecutionMode};
use crate::agent_core::engine::reflection::{ProactiveDecomposition, ReflectionDeps};
use crate::agent_core::runner::orchestrator_port::{
    PlanPhaseParams, PlanPhaseResult, PlanPhaseYield,
};
use crate::error::{js_error, session_error};

fn transition(
    params: &PlanPhaseParams,
    run_ctx: &EngineRunContext,
    auto_transition: bool,
) -> Result<AgentState, AppError> {
    handle_plan_phase_transition(
        &params.agent_state,
        &mut run_ctx.execution_journal.borrow_mut(),
        Some(&params.response_text),
        auto_transition,
    )
    .map_err(|e| AppError::new(e.to_string()))
}

pub async fn port_handle_plan_phase(
    deps: Rc<dyn ReflectionDeps>,
    params: PlanPhaseParams,
    run_ctx: Rc<EngineRunContext>,
) -> Result<PlanPhaseResult, AppError> {
    let chat_id = params.chat_id.clone();
    let phase = params.agent_state.phase;

    // Interactive only: background, worker and node runs fall to the auto-transition.
    if params.mode == RunnerMode::Interactive
        && matches!(phase, AgentPhase::Planning | AgentPhase::Replanning)
    {
        let manager = deps.session_manager();
        let last_user_message = manager
            .extract_last_user_message(&run_ctx.session)
            .map_err(session_error)?;

        // A goal block goes to the background, before the plan-review logic: a terminating yield,
        // so the goal does not run inline as well.
        let task_manager = deps.task_manager();
        if phase == AgentPhase::Planning
            && let Some(task_manager) = task_manager
            && let Some(goal_block) = parse_goal_block(&params.response_text).filter(|g| g.is_goal)
        {
            // The person's last turn, never the tool-result turn.
            let last_user_content = manager
                .extract_last_user_content(&run_ctx.session)
                .map_err(session_error)?;
            let rich = run_ctx.attachments.as_ref().is_some_and(|a| !a.is_empty())
                || matches!(&last_user_content, Some(Value::Array(blocks))
                    if blocks.iter().any(is_not_text));
            let conversation_scope = run_ctx
                .conversation_scope
                .clone()
                .unwrap_or_else(|| chat_id.clone());
            let goal_tree = if rich {
                None
            } else {
                Some(
                    build_goal_tree_from_block(
                        &goal_block,
                        &conversation_scope,
                        &last_user_message,
                        Some(&params.response_text),
                    )
                    .map_err(|e| AppError::new(e.to_string()))?,
                )
            };
            let node_count = goal_tree
                .as_ref()
                .map_or(goal_block.nodes.len() as f64, |tree| {
                    tree.nodes.len() as f64 - 1.0
                });
            let mut ack = JsString::from("Working on: ");
            ack.push(&last_user_message.slice(0, Some(80)));
            ack.push_str(&format!(
                " ({} step{}, ~{} min). I'll update you as I go.",
                sb_js::number::number_to_string(node_count),
                if node_count != 1.0 { "s" } else { "" },
                sb_js::number::number_to_string(goal_block.estimated_minutes),
            ));
            let handed_off = task_manager.submit(
                chat_id.clone(),
                run_ctx
                    .channel_type
                    .clone()
                    .unwrap_or_else(|| "cli".to_owned()),
                last_user_message.to_string_lossy(),
                Some(TaskControlSubmitOptions {
                    origin: None,
                    trigger_name: None,
                    workspace_policy: None,
                    supervisor_mode: None,
                    goal_tree,
                    force_shared_planning: rich.then_some(true),
                    user_content: user_content_option(last_user_content.as_ref())?,
                    attachments: run_ctx.attachments.clone().filter(|a| !a.is_empty()),
                    orchestrator: None,
                    conversation_id: Some(conversation_scope),
                    user_id: Some(run_ctx.identity_key.clone()),
                    parent_id: None,
                    goal_root_id: None,
                    agent_id: None,
                    campaign_id: None,
                }),
            )?;
            // The person who asked is still the one to ask, under the new task.
            let run_id = deps
                .get_task_execution_context()
                .and_then(|c| c.task_run_id);
            let chat_work = deps.chat_work();
            let asker = if run_ctx.tool_exec_mode == ToolExecutionMode::Interactive {
                Some(run_ctx.user_id.clone())
            } else {
                waiting_person_of(&chat_work, run_id.as_deref())?.map(|p| p.user_id)
            };
            if let Some(asker) = asker {
                note_waiting_person(
                    &chat_work,
                    handed_off.id.as_str(),
                    handed_off.origin.as_ref().map(|o| o.as_str()),
                    handed_off.campaign_id.as_deref(),
                    asker.as_deref(),
                )?;
            }
            inherit_write_hold(&chat_work, run_id.as_deref(), handed_off.id.as_str())?;
            return Ok(PlanPhaseResult {
                agent_state: params.agent_state,
                r#yield: Some(PlanPhaseYield::GoalHandoff { visible_text: ack }),
            });
        }

        // The explicit plan-review gate: not in autonomous mode. The plan is recorded without a
        // transition, parked behind the write-blocking gate and shown.
        if params.tool_call_count == 0.0
            && user_explicitly_asked_for_plan(&last_user_message).map_err(js_error)?
            && draft_looks_like_internal_plan_artifact(
                &params.response_text,
                Some(&run_ctx.last_tool_names.borrow().clone()),
            )
            .map_err(js_error)?
            && !deps.dm_policy().is_some_and(|policy| {
                policy.is_autonomous_active(&chat_id, run_ctx.user_id.as_deref())
            })
        {
            let mut agent_state = transition(&params, &run_ctx, false)?;
            if agent_state.phase == AgentPhase::Planning {
                agent_state = start(
                    deps.run_proactive_goal_decomposition(ProactiveDecomposition {
                        conversation_scope: run_ctx
                            .conversation_scope
                            .clone()
                            .unwrap_or_else(|| chat_id.clone()),
                        user_message: last_user_message.clone(),
                        chat_id: chat_id.clone(),
                        session: run_ctx.session.clone(),
                        agent_state,
                        signal: None,
                        on_usage: run_ctx.on_usage.clone(),
                    }),
                )
                .await?;
            }
            let stripped = strip_internal_decision_markers(Some(&params.response_text));
            let shown = if stripped.is_empty() {
                params.response_text.clone()
            } else {
                stripped
            };
            deps.require_plan_review(
                &chat_id,
                "user explicitly asked to review a plan first",
                &apply_visible_response_contract(&last_user_message, &shown).map_err(js_error)?,
                &run_ctx.identity_key,
            )?;
            let plan_text = manager
                .get_pending_plan_review_visible_text(&chat_id)
                .unwrap_or_default();
            return Ok(PlanPhaseResult {
                agent_state,
                r#yield: Some(PlanPhaseYield::PlanReview {
                    visible_text: plan_text,
                }),
            });
        }
    }

    let agent_state = transition(&params, &run_ctx, true)?;
    Ok(PlanPhaseResult {
        agent_state,
        r#yield: None,
    })
}

/// `b.type !== "text"`, which reads `type` of any block.
fn is_not_text(block: &Value) -> bool {
    !property(block, "type")
        .as_str()
        .is_some_and(|kind| kind == "text")
}

/// `...(lastUserContent ? { userContent: lastUserContent } : {})`.
fn user_content_option(
    content: Option<&Value>,
) -> Result<Option<TaskControlSubmitOptionsUserContent>, AppError> {
    let Some(content) = content.filter(|c| sb_js::json::truthy(c)) else {
        return Ok(None);
    };
    let ConversationMessage::User(sent) = to_contract(&user(content.clone())) else {
        return Ok(None);
    };
    Ok(Some(match sent.content {
        UserContent::Text(text) => {
            TaskControlSubmitOptionsUserContent::V0(Box::new(text.to_string_lossy()))
        }
        UserContent::Blocks(blocks) => TaskControlSubmitOptionsUserContent::Array(Box::new(blocks)),
    }))
}
