//! The once-per-run proactive decomposition.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::agent_state::AgentState;
use sb_js::json::Value;
use sb_log::{Meta, get_logger_safe};
use sb_rt::{start, yield_now};

use super::engine_deps::EngineRunContext;
use super::port::PortDeps;
use super::reflection::ProactiveDecomposition;
use crate::agent_core::runner::orchestrator_port::GoalDecompositionParams;

fn info(message: &str, meta: Meta) -> Result<(), AppError> {
    get_logger_safe()
        .info(message, Some(meta))
        .map_err(|e| AppError::new(e.message))
}

pub async fn decompose_goals_if_planning(
    deps: Rc<dyn PortDeps>,
    params: GoalDecompositionParams,
    run_ctx: Rc<EngineRunContext>,
) -> Result<AgentState, AppError> {
    // A run that is a node of an existing plan does not plan again, and does not claim the
    // once-per-run flag: that flag makes the run's end settle the tree of its scope.
    if run_ctx.goals_decomposed.get() {
        return Ok(params.agent_state);
    }
    let mut meta = Meta::new();
    meta.insert("chatId", Value::from(params.chat_id.as_str()));
    if run_ctx.real_tree_run {
        // One agent on the real tree: no plan, no nodes.
        info(
            "Real-tree run skips goal decomposition — one agent, no plan",
            meta,
        )?;
        return Ok(params.agent_state);
    }
    if let Some(goal) = &run_ctx.goal_context {
        meta.insert("rootId", Value::from(goal.root_id.as_str()));
        meta.insert("nodeId", Value::from(goal.node_id.as_str()));
        info(
            "Sub-goal worker skips goal decomposition — it is a node of an existing plan",
            meta,
        )?;
        return Ok(params.agent_state);
    }
    run_ctx.goals_decomposed.set(true);
    let user_message = deps
        .session_manager()
        .extract_last_user_message(&run_ctx.session)
        .map_err(|e| AppError::new(e.to_string()))?;
    let decomposed = start(
        deps.run_proactive_goal_decomposition(ProactiveDecomposition {
            // The resolved scope: the monitor's episode and the tree's cleanup key off it.
            conversation_scope: run_ctx
                .conversation_scope
                .clone()
                .unwrap_or_else(|| params.chat_id.clone()),
            user_message,
            chat_id: params.chat_id,
            session: run_ctx.session.clone(),
            agent_state: params.agent_state,
            signal: params.signal,
            // The plan's calls are this run's spend.
            on_usage: run_ctx.on_usage.clone(),
        }),
    );
    // An `async` method that returns the promise.
    yield_now().await;
    decomposed.await
}
