//! The methods of the second half of `orchestrator.ts` (unit W8-AG2) that the first half calls.
//! Each panics until that unit ports it.

use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::TaskClassification;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState};
use sb_contracts::agents::providers::provider_core_interface::{TokenUsage, ToolCall, ToolResult};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::learning::error_signature::ErrorSignature;
use sb_contracts::learning::feedback::response_attribution::RunResponse;
use sb_contracts::tasks::types::TaskProgressSignal;
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::engine_deps::ToolExecutionMode;
use sb_engine::agent_core::engine::port::TrajectoryCredit;
use sb_engine::agent_core::engine::reflection::{ProactiveDecomposition, ReactiveDecomposition};
use sb_engine::agent_core::runner::orchestrator_port::AgentRunSetupInput;
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_js::json::Value;
use sb_kernel::agent_core::model::model_gateway::ModelGateway;
use sb_providers::agents::providers::selection::task_aware_provider::TaskAwareOptions;
use sb_session::agents::orchestrator_session_manager::SessionRef;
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
    pub record_auxiliary_usage: Option<super::engine_bridge::ProviderUsageHook>,
    /// The profile is left as it is, where the prompt would be read for it.
    pub leave_profile: bool,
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
        provider_name: &str,
        usage: Option<&TokenUsage>,
        handler: Option<&UsageHandler>,
        model_id: Option<&str>,
    ) -> Result<(), AppError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self.test_hooks.record_auxiliary_usage.clone() {
            hook(provider_name, usage, handler, model_id);
            return Ok(());
        }
        let _ = (provider_name, usage, handler, model_id);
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

    pub(crate) fn build_run_response(
        &self,
        _chat_id: &str,
    ) -> Result<Option<RunResponse>, AppError> {
        not_ported("buildRunResponse")
    }

    pub(crate) fn settle_run_response(
        &self,
        _chat_id: &str,
        _tool_exec_mode: ToolExecutionMode,
    ) -> Result<(), AppError> {
        not_ported("settleRunResponse")
    }

    pub(crate) fn record_in_run_trajectory_credit(
        &self,
        _credit: TrajectoryCredit,
    ) -> Result<(), AppError> {
        not_ported("recordInRunTrajectoryCredit")
    }

    pub(crate) fn maybe_compact_session(
        &self,
        _session: &SessionRef,
        _provider_name: &str,
        _model_id: Option<&str>,
        _system_prompt: &JsString,
        _tool_chars: f64,
    ) -> Result<(), AppError> {
        not_ported("maybeCompactSession")
    }

    pub(crate) fn build_task_aware_provider(
        &self,
        _primary_name: &str,
        _task: &TaskClassification,
        _phase: AgentPhase,
        _options: TaskAwareOptions,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        not_ported("buildTaskAwareProvider")
    }

    pub(crate) fn build_tool_batch_progress_signal(
        &self,
        _prompt: &JsString,
        _title: &JsString,
        _tool_calls: &[ToolCall],
        _language: ProgressLanguage,
    ) -> Result<TaskProgressSignal, AppError> {
        not_ported("buildToolBatchProgressSignal")
    }

    pub(crate) fn maybe_update_user_profile_from_prompt(
        &self,
        _chat_id: String,
        _identity_key: String,
        _query_text: JsString,
        _user_id: Option<String>,
        _channel_type: Option<String>,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        #[cfg(any(test, feature = "test-hooks"))]
        if self.test_hooks.leave_profile {
            return Box::pin(std::future::ready(Ok(())));
        }
        not_ported("maybeUpdateUserProfileFromPrompt")
    }

    pub(crate) fn emit_tool_result(
        &self,
        _chat_id: &str,
        _call: &ToolCall,
        _result: &ToolResult,
        _error_signature: Option<&ErrorSignature>,
    ) {
        not_ported("emitToolResult")
    }

    pub(crate) fn run_proactive_goal_decomposition(
        self: &Rc<Self>,
        _opts: ProactiveDecomposition,
    ) -> LocalFuture<'static, Result<AgentState, AppError>> {
        not_ported("runProactiveGoalDecomposition")
    }

    pub(crate) fn run_reactive_goal_decomposition(
        self: &Rc<Self>,
        _opts: ReactiveDecomposition,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        not_ported("runReactiveGoalDecomposition")
    }

    pub(crate) fn build_fresh_run_session(
        &self,
        _request: &AgentRunSetupInput,
        _query_text: &JsString,
        _supports_vision: bool,
    ) -> Result<SessionRef, AppError> {
        not_ported("buildFreshRunSession")
    }

    /// `new ModelGateway(this.silentStream)`.
    pub(crate) fn create_gateway(self: &Rc<Self>) -> Rc<ModelGateway> {
        not_ported("silentStream")
    }
}
