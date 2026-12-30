//! The mid-run memory refresh, and the instinct ids an interactive one brings.

use std::rc::Rc;

use sb_contracts::agents::agent_state::AgentState;
use sb_js::JsString;
use sb_kernel::agent_core::engine::instinct_scope::instinct_scope_key;
use sb_turn::agents::orchestrator_loop_shared::{
    NewInstinctIds, RefreshMemoryParams, RefreshMemoryResult, Refreshing, refresh_memory_if_needed,
};

use super::ToolTurnDeps;
use crate::agent_core::engine::engine_deps::{EngineRunContext, ToolExecutionMode};

/// Merges the ids a re-retrieval brought into the run's set, and reports them as shown now.
fn new_instinct_ids(deps: Rc<dyn ToolTurnDeps>, chat_id: String) -> NewInstinctIds {
    Box::new(move |ids: &[String]| {
        let task_run_id = || {
            deps.get_task_execution_context()
                .and_then(|c| c.task_run_id)
        };
        let key = instinct_scope_key(&chat_id, task_run_id().as_deref());
        let held = deps.current_session_instinct_ids();
        let mut merged: Vec<String> = held.borrow().get(&key).cloned().unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        merged.retain(|id| seen.insert(id.clone()));
        merged.extend(ids.iter().filter(|id| seen.insert((*id).clone())).cloned());
        merged.truncate(200);
        held.borrow_mut().replace(key, merged);
        deps.note_guidance_shown(&chat_id, ids, task_run_id().as_deref())
    })
}

/// Re-retrieves when the refresher triggers. An interactive turn asks about the request pinned
/// at setup, any other about the stable task prompt.
pub async fn refresh_after_tools(
    deps: Rc<dyn ToolTurnDeps>,
    run_ctx: Rc<EngineRunContext>,
    task_description: JsString,
    state: AgentState,
) -> RefreshMemoryResult {
    let interactive = run_ctx.tool_exec_mode == ToolExecutionMode::Interactive;
    let query_context = if interactive || task_description.is_empty() {
        run_ctx.request_text.clone()
    } else {
        task_description
    };
    refresh_memory_if_needed(RefreshMemoryParams {
        memory_refresher: run_ctx
            .memory_refresher
            .clone()
            .map(|r| Rc::new(Rc::new(r)) as Rc<dyn Refreshing>),
        iteration: state.iteration,
        query_context,
        chat_id: run_ctx.chat_id.clone(),
        agent_state: state,
        on_new_instinct_ids: interactive.then(|| new_instinct_ids(deps, run_ctx.chat_id.clone())),
    })
    .await
}
