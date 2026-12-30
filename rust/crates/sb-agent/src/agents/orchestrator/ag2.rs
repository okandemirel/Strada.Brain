//! The methods of the second half of `orchestrator.ts` (unit W8-AG2) that the first half calls.
//! Each panics until that unit ports it.

use std::rc::Rc;

use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::providers::provider_core_interface::{
    TokenUsage, ToolCall, ToolDefinition, ToolResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::tasks::types::TaskProgressSignal;
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_js::json::Value;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    RuntimeArtifactEvaluation, ToolExecutionOptions, UsageHandler, VisibilityReviewParams,
    VisibilityReviewResult,
};
use sb_turn::agents::orchestrator_write_gate::ChatWriteHost;

use super::{Orchestrator, WorkerToolMetadata};
use crate::error::AgentError;

/// What a test puts in place of a method of the second half, or of the engine.
#[cfg(any(test, feature = "test-hooks"))]
#[derive(Clone, Default)]
pub struct TestHooks {
    pub register_tool: Option<RegisterToolHook>,
    pub chat_write_host: Option<ChatWriteHostHook>,
    pub handle_message: Option<HandleMessageHook>,
    pub normalize_interactive_text: Option<NormalizeTextHook>,
    pub record_provider_usage: Option<super::engine_bridge::ProviderUsageHook>,
    pub record_execution_trace: Option<super::engine_bridge::ExecutionTraceHook>,
    pub record_phase_outcome: Option<super::engine_bridge::PhaseOutcomeHook>,
}

#[cfg(any(test, feature = "test-hooks"))]
pub type RegisterToolHook =
    Rc<dyn Fn(&Orchestrator, Rc<dyn ITool>, Option<WorkerToolMetadata>) -> Result<(), AgentError>>;

#[cfg(any(test, feature = "test-hooks"))]
pub type ChatWriteHostHook = Rc<dyn Fn(&Orchestrator) -> ChatWriteHost>;
#[cfg(any(test, feature = "test-hooks"))]
pub type HandleMessageHook =
    Rc<dyn Fn(IncomingMessage) -> LocalFuture<'static, Result<(), AppError>>>;
#[cfg(any(test, feature = "test-hooks"))]
pub type NormalizeTextHook = Rc<dyn Fn(&Value) -> JsString>;

fn not_ported(name: &str) -> ! {
    panic!("W8-AG2: Orchestrator.{name} is not ported yet")
}

#[cfg(any(test, feature = "test-hooks"))]
impl Orchestrator {
    /// What `registerTool` ends with, for a test that knows the metadata it arrives at.
    pub fn put_tool_for_tests(&self, tool: Rc<dyn ITool>, metadata: WorkerToolMetadata) {
        let definition = ToolDefinition {
            name: tool.name(),
            description: tool.description(),
            input_schema: tool.input_schema(),
        };
        self.tools
            .borrow_mut()
            .replace(definition.name.clone(), tool);
        self.tool_metadata_by_name
            .borrow_mut()
            .replace(definition.name.clone(), metadata);
        let mut definitions = self.tool_definitions.borrow_mut();
        match definitions.iter_mut().find(|d| d.name == definition.name) {
            Some(held) => *held = definition,
            None => definitions.push(definition),
        }
    }

    /// The names of the tool definitions, in order.
    pub fn held_tools_for_tests(&self) -> Vec<String> {
        self.tool_definitions
            .borrow()
            .iter()
            .map(|d| d.name.clone())
            .collect()
    }

    /// The names and metadata held, in order.
    pub fn tool_metadata_for_tests(&self) -> Vec<(String, WorkerToolMetadata)> {
        self.tool_metadata_by_name
            .borrow()
            .iter()
            .map(|(name, metadata)| (name.clone(), metadata.clone()))
            .collect()
    }
}

impl Orchestrator {
    pub(crate) fn register_tool(
        &self,
        tool: Rc<dyn ITool>,
        metadata: Option<WorkerToolMetadata>,
    ) -> Result<(), AgentError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self.test_hooks.register_tool.clone() {
            return hook(self, tool, metadata);
        }
        let _ = (tool, metadata);
        not_ported("registerTool")
    }

    pub(crate) fn chat_write_host(&self) -> Result<ChatWriteHost, AgentError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self.test_hooks.chat_write_host.clone() {
            return Ok(hook(self));
        }
        not_ported("chatWriteHost")
    }

    pub fn handle_message(
        self: &Rc<Self>,
        msg: IncomingMessage,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self.test_hooks.handle_message.clone() {
            return hook(msg);
        }
        let _ = msg;
        not_ported("handleMessage")
    }

    pub(crate) fn normalize_interactive_text(&self, value: &Value) -> JsString {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self.test_hooks.normalize_interactive_text.clone() {
            return hook(value);
        }
        let _ = value;
        not_ported("normalizeInteractiveText")
    }

    pub(crate) fn record_auxiliary_usage(
        &self,
        _provider_name: &str,
        _usage: Option<&TokenUsage>,
        _handler: Option<&UsageHandler>,
        _model_id: Option<&str>,
    ) -> Result<(), AppError> {
        not_ported("recordAuxiliaryUsage")
    }

    pub(crate) fn record_runtime_artifact_evaluation(
        &self,
        _params: &RuntimeArtifactEvaluation<'_>,
    ) -> Result<(), AppError> {
        not_ported("recordRuntimeArtifactEvaluation")
    }

    pub(crate) fn run_visibility_review(
        self: &Rc<Self>,
        _params: VisibilityReviewParams,
    ) -> LocalFuture<'static, Result<VisibilityReviewResult, AppError>> {
        not_ported("runVisibilityReview")
    }

    pub(crate) fn execute_tool_calls(
        self: &Rc<Self>,
        _chat_id: String,
        _tool_calls: Vec<ToolCall>,
        _options: ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>> {
        not_ported("executeToolCalls")
    }

    pub(crate) fn phase_refuses(&self, _tool_name: &str, _phase: AgentPhase) -> bool {
        not_ported("phaseRefuses")
    }

    pub(crate) fn build_structured_progress_signal(
        &self,
        _prompt: &JsString,
        _title: &JsString,
        _signal: TaskProgressSignal,
        _language: Option<ProgressLanguage>,
    ) -> Result<TaskProgressSignal, AppError> {
        not_ported("buildStructuredProgressSignal")
    }

    // The second half's own callers only. Their arguments are that unit's to declare.
    pub(crate) fn build_run_response(&self) {
        not_ported("buildRunResponse")
    }

    pub(crate) fn settle_run_response(&self) {
        not_ported("settleRunResponse")
    }

    pub(crate) fn record_in_run_trajectory_credit(&self) {
        not_ported("recordInRunTrajectoryCredit")
    }

    pub(crate) fn maybe_compact_session(&self) {
        not_ported("maybeCompactSession")
    }

    pub(crate) fn build_task_aware_provider(&self) {
        not_ported("buildTaskAwareProvider")
    }

    pub(crate) fn build_tool_batch_progress_signal(&self) {
        not_ported("buildToolBatchProgressSignal")
    }

    pub(crate) fn maybe_update_user_profile_from_prompt(&self) {
        not_ported("maybeUpdateUserProfileFromPrompt")
    }

    pub(crate) fn emit_tool_result(&self) {
        not_ported("emitToolResult")
    }

    pub(crate) fn run_proactive_goal_decomposition(&self) {
        not_ported("runProactiveGoalDecomposition")
    }

    pub(crate) fn run_reactive_goal_decomposition(&self) {
        not_ported("runReactiveGoalDecomposition")
    }

    pub(crate) fn build_fresh_run_session(&self) {
        not_ported("buildFreshRunSession")
    }
}

#[cfg(any(test, feature = "test-hooks"))]
impl Orchestrator {
    /// How many breaker scopes are held.
    pub fn breaker_scopes_for_tests(&self) -> usize {
        self.tool_consecutive_errors.borrow().len()
    }
}
