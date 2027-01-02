//! What a test puts in place of a method.

use std::rc::Rc;

use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::{AppError, LocalFuture};

/// What a test puts in place of a method, here or in the engine.
#[cfg(any(test, feature = "test-hooks"))]
#[derive(Clone, Default)]
pub struct TestHooks {
    pub handle_message: Option<HandleMessageHook>,
    pub record_provider_usage: Option<super::engine_bridge::ProviderUsageHook>,
    pub record_execution_trace: Option<super::engine_bridge::ExecutionTraceHook>,
    pub record_phase_outcome: Option<super::engine_bridge::PhaseOutcomeHook>,
    pub record_auxiliary_usage: Option<super::engine_bridge::ProviderUsageHook>,
    /// In place of `providerRouter` where the supervisor strategy is made.
    pub provider_routing: Option<
        Rc<dyn sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::ProviderRouting>,
    >,
    /// In place of the write review: called, and the write approved.
    pub review_self_managed_write: Option<Rc<dyn Fn()>>,
    /// In place of the clarification reviewer of `ask_user`.
    pub ask_user_clarification: Option<ClarificationHook>,
    /// Told of each run trajectory handed to the pipeline; the write goes on.
    pub record_trajectory: Option<Rc<dyn Fn()>>,
    /// Told the chat, verdict and run id of each run whose instinct credits are settled.
    pub clear_run_instinct_credits: Option<CreditsHook>,
}

#[cfg(any(test, feature = "test-hooks"))]
pub type CreditsHook = Rc<dyn Fn(&str, Option<bool>, Option<&str>)>;

#[cfg(any(test, feature = "test-hooks"))]
pub type ClarificationHook =
    Rc<dyn Fn() -> sb_turn::agents::orchestrator_clarification::ClarificationIntervention>;

#[cfg(any(test, feature = "test-hooks"))]
impl super::Orchestrator {
    /// `executeToolCalls`.
    pub fn execute_tool_calls_for_tests(
        self: &Rc<Self>,
        chat_id: &str,
        calls: Vec<sb_contracts::agents::providers::provider_core_interface::ToolCall>,
        options: sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionOptions,
    ) -> LocalFuture<
        'static,
        Result<Vec<sb_contracts::agents::providers::provider_core_interface::ToolResult>, AppError>,
    > {
        self.execute_tool_calls(chat_id.to_owned(), calls, options)
    }

    /// `reviewSelfManagedWriteOperation`, as `(approved, reason)`.
    pub async fn review_write_for_tests(
        self: Rc<Self>,
        chat_id: &str,
        tool_name: &str,
        input: sb_js::json::Value,
        options: sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionOptions,
    ) -> Result<(bool, Option<String>), AppError> {
        let review = self
            .review_self_managed_write_operation(
                chat_id.to_owned(),
                tool_name.to_owned(),
                input,
                sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionMode::Interactive,
                options,
            )
            .await?;
        Ok((review.approved, review.reason))
    }

    pub fn is_write_operation_for_tests(&self, tool_name: &str) -> bool {
        self.is_write_operation(tool_name)
    }

    /// `activeRunScopes.size`.
    pub fn active_run_scope_count_for_tests(&self) -> usize {
        self.active_run_scopes.borrow().len()
    }

    /// Whether `sessionManager.sessionLocks` holds a lock for this chat.
    pub fn session_locked_for_tests(&self, chat_id: &str) -> bool {
        self.session_manager
            .session_locks
            .borrow()
            .contains_key(chat_id)
    }

    /// The `commandGate` field.
    pub fn command_gate_for_tests(&self) -> Option<Rc<dyn sb_contracts::traits::CommandGate>> {
        self.command_gate.borrow().clone()
    }

    /// `isParallelSafeToolCall` of a call with no input.
    pub fn is_parallel_safe_for_tests(&self, tool_name: &str) -> bool {
        self.is_parallel_safe_tool_call(
            &sb_contracts::agents::providers::provider_core_interface::ToolCall {
                id: "t1".into(),
                name: tool_name.to_owned().into(),
                input: sb_js::json::Value::Object(sb_js::json::Object::new()),
                provider_metadata: None,
            },
        )
    }

    pub fn phase_refuses_for_tests(
        &self,
        tool_name: &str,
        phase: sb_contracts::agents::agent_state::AgentPhase,
    ) -> bool {
        self.phase_refuses(tool_name, phase)
    }

    /// The keys of `askUserBlockCounts`.
    pub fn ask_user_block_keys_for_tests(&self) -> Vec<String> {
        self.ask_user_block_counts
            .borrow()
            .keys()
            .cloned()
            .collect()
    }
}

#[cfg(any(test, feature = "test-hooks"))]
pub type HandleMessageHook =
    Rc<dyn Fn(IncomingMessage) -> LocalFuture<'static, Result<(), AppError>>>;

/// The private members the ported turn tests call.
impl super::Orchestrator {
    pub fn silent_stream_for_tests(
        self: Rc<Self>,
        args: sb_kernel::agent_core::model::model_gateway::SilentStreamArgs,
    ) -> LocalFuture<
        'static,
        Result<
            sb_contracts::agents::providers::provider_core_interface::ProviderResponse,
            AppError,
        >,
    > {
        Box::pin(self.silent_stream(args))
    }

    pub fn run_response_for_tests(
        &self,
        chat_id: &str,
    ) -> Result<Option<sb_contracts::learning::feedback::response_attribution::RunResponse>, AppError>
    {
        self.build_run_response(chat_id)
    }

    pub fn settle_run_response_for_tests(
        &self,
        chat_id: &str,
        mode: sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionMode,
    ) -> Result<(), AppError> {
        self.settle_run_response(chat_id, mode)
    }

    pub fn emit_tool_result_for_tests(
        &self,
        chat_id: &str,
        call: &sb_contracts::agents::providers::provider_core_interface::ToolCall,
        result: &sb_contracts::agents::providers::provider_core_interface::ToolResult,
        signature: Option<&sb_contracts::learning::error_signature::ErrorSignature>,
    ) -> Result<(), AppError> {
        self.emit_tool_result(chat_id, call, result, signature)
    }

    pub fn resilience_event_for_tests(
        &self,
        event: &sb_contracts::agent_core::events::agent_event::AgentEvent,
        language: &str,
        enqueue: &mut dyn FnMut(sb_js::JsString, bool),
    ) -> Result<(), AppError> {
        self.render_interactive_resilience_event(event, language, enqueue)
    }

    pub fn intervention_deps_for_tests(
        self: &Rc<Self>,
    ) -> Rc<dyn sb_turn::agents::orchestrator_intervention_pipeline::deps::InterventionDeps> {
        self.build_intervention_deps(None)
    }

    /// `currentSessionInstinctIds.set(..)`, or `.delete(..)` with no ids.
    pub fn set_run_instinct_ids_for_tests(&self, key: &str, ids: Option<Vec<String>>) {
        let mut all = self.current_session_instinct_ids.borrow_mut();
        match ids {
            Some(ids) => {
                all.replace(key.to_owned(), ids);
            }
            None => {
                all.remove(key);
            }
        }
    }

    /// `recordInRunTrajectoryCredit`.
    pub fn record_in_run_trajectory_credit_for_tests(
        &self,
        credit: sb_engine::agent_core::engine::port::TrajectoryCredit,
    ) -> Result<(), AppError> {
        self.record_in_run_trajectory_credit(credit)
    }

    /// `orchestrator["interactionPolicy"]`.
    pub fn interaction_policy_for_tests(&self) -> Rc<super::SharedInteractionPolicy> {
        self.interaction_policy.clone()
    }
}
