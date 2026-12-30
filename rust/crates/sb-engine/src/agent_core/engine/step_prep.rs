//! What one step is rebuilt from, and the two history trims.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ToolDefinition;
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::{Meta, get_logger};
use sb_providers::agents::providers::selection::task_aware_provider::TaskAwareOptions;
use sb_session::agents::orchestrator_session_manager::SessionRef;
use sb_verify::agents::autonomy::control_loop_tracker::restrict_to_progress_tools;
use sb_verify::agents::autonomy::node_tool_offer::{is_node_scoped_task, select_node_tools};

use super::context_trim::trim_context_window_for_run;
use super::port::EnginePort;
use super::prepare_iteration::{self, prepare_iteration};
use crate::agent_core::runner::orchestrator_port::{
    IterationPort, PrepareIterationParams, PreparedIteration, TrimMode,
};

fn name_of(tool: &ToolDefinition) -> &str {
    &tool.name
}

fn names(tools: &[ToolDefinition]) -> Vec<String> {
    tools.iter().map(|t| t.name.clone()).collect()
}

fn name_list(names: &[String]) -> Value {
    Value::Array(names.iter().map(|n| Value::from(n.as_str())).collect())
}

fn logged(result: Result<(), sb_js::JsError>) -> Result<(), AppError> {
    result.map_err(crate::error::js_error)
}

impl IterationPort for EnginePort {
    fn prepare_iteration(
        &self,
        params: PrepareIterationParams,
    ) -> Result<PreparedIteration, AppError> {
        let c = self.ctx()?;
        let mut prepared = prepare_iteration(
            self.deps.as_ref(),
            &prepare_iteration::PrepareIterationParams {
                prompt: params.prompt,
                identity_key: params.identity_key.clone(),
                agent_state: params.agent_state.clone(),
                // The run's prompt as setup built it: the same bytes on every step.
                system_prompt: c.system_prompt.borrow().clone(),
                fallback_provider: params.fallback_provider,
                tool_turn_affinity: params.tool_turn_affinity,
                project_world_fingerprint: None,
                enable_goal_detection: params.enable_goal_detection,
                fixed_execution_strategy: c.fixed_execution_strategy.clone(),
                iteration_health: Some(params.iteration_health),
            },
            &params.execution_journal.borrow(),
        )?;
        if c.restrict_to_progress_tools.get() {
            // One turn with nothing left to read.
            c.restrict_to_progress_tools.set(false);
            let restricted =
                restrict_to_progress_tools(&prepared.current_tool_definitions, name_of);
            let offered = names(&restricted);
            let mut meta = Meta::new();
            meta.insert("chatId", Value::from(c.chat_id.as_str()));
            meta.insert("offered", name_list(&offered));
            let logger = get_logger().map_err(|e| AppError::new(e.to_string()))?;
            logged(logger.warn(
                "Tool list restricted to progress tools for one turn after repeated read-only streaks",
                Some(meta),
            ))?;
            prepared.current_tool_definitions = restricted;
            prepared.current_tool_names = offered;
        }
        // A plan node's worker sees the tools its task names, their families and the core.
        // Execution still resolves from the full registry.
        let task_text = params.agent_state.task_description.to_string_lossy();
        if is_node_scoped_task(&task_text) {
            let offer = select_node_tools(&task_text, &prepared.current_tool_definitions, name_of);
            if offer.narrowed {
                if !self.node_offer_logged.borrow().ptr_eq(&Rc::downgrade(&c)) {
                    *self.node_offer_logged.borrow_mut() = Rc::downgrade(&c);
                    let mut meta = Meta::new();
                    meta.insert("chatId", Value::from(c.chat_id.as_str()));
                    meta.insert("named", name_list(&offer.named));
                    meta.insert("offered", Value::Number(offer.offered.len() as f64));
                    meta.insert("withheld", Value::Number(offer.withheld as f64));
                    let logger = get_logger().map_err(|e| AppError::new(e.to_string()))?;
                    logged(logger.info(
                        "Node tool offer narrowed to what the node names",
                        Some(meta),
                    ))?;
                }
                prepared.current_tool_names = names(&offer.offered);
                prepared.current_tool_definitions = offer.offered;
            }
        }
        *c.execution_strategy.borrow_mut() = Some(prepared.execution_strategy.clone());
        *c.last_assignment.borrow_mut() = Some(prepared.current_assignment.clone());
        *c.last_tool_names.borrow_mut() = prepared.current_tool_names.clone();
        // The unwrapped provider's capabilities, though the call goes through the chain.
        *c.last_provider_capabilities.borrow_mut() = Some(prepared.current_provider.capabilities());
        let resilient = self.deps.build_task_aware_provider(
            &prepared.current_assignment.provider_name,
            &prepared.execution_strategy.task,
            params.agent_state.phase,
            TaskAwareOptions {
                model_id: prepared.current_assignment.model_id.clone(),
                identity_key: Some(params.identity_key),
                // The pin, not "one provider in the strategy": a soft preference still fails
                // over within the turn.
                pinned: Some(prepared.execution_strategy.provider_pinned),
                substitution: prepared.current_assignment.substitution.clone(),
            },
        )?;
        if let Some(resilient) = resilient {
            prepared.current_provider = resilient;
        }
        Ok(PreparedIteration {
            execution_strategy: prepared.execution_strategy,
            active_prompt: prepared.active_prompt,
            turn_context: prepared.turn_context,
            current_assignment: prepared.current_assignment,
            current_provider: prepared.current_provider,
            current_tool_definitions: prepared.current_tool_definitions,
            current_tool_names: prepared.current_tool_names,
        })
    }

    // Both drop turns from the head of the history; what a memory refresh recalled into a
    // dropped turn goes back on the turn about to be sent.
    fn maybe_compact_session(
        &self,
        session: &SessionRef,
        provider_name: &str,
        model_id: Option<&str>,
        system_prompt: &JsString,
        tool_chars: f64,
    ) -> Result<(), AppError> {
        self.deps.maybe_compact_session(
            session,
            provider_name,
            model_id,
            system_prompt,
            tool_chars,
        )?;
        self.ctx()?
            .recall_ledger
            .borrow_mut()
            .restore(&mut session.borrow_mut().messages)
            .map_err(crate::error::js_error)?;
        Ok(())
    }

    fn trim_context_window(&self, session: &SessionRef, _mode: TrimMode) -> Result<(), AppError> {
        let c = self.ctx()?;
        trim_context_window_for_run(self.deps.as_ref(), session, &c)?;
        c.recall_ledger
            .borrow_mut()
            .restore(&mut session.borrow_mut().messages)
            .map_err(crate::error::js_error)?;
        Ok(())
    }
}
