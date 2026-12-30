//! The methods of the second half of `orchestrator.ts` (unit W8-AG2) that the first half calls.
//! Each panics until that unit ports it.

use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::TaskClassification;
use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::providers::provider_core_interface::{TokenUsage, ToolCall, ToolResult};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::learning::error_signature::ErrorSignature;
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::port::TrajectoryCredit;
use sb_providers::agents::providers::selection::task_aware_provider::TaskAwareOptions;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    RuntimeArtifactEvaluation, UsageHandler, VisibilityReviewParams, VisibilityReviewResult,
};

use super::Orchestrator;

/// What a test puts in place of a method of the second half, or of the engine.
#[cfg(any(test, feature = "test-hooks"))]
#[derive(Clone, Default)]
pub struct TestHooks {
    pub handle_message: Option<HandleMessageHook>,
    pub record_provider_usage: Option<super::engine_bridge::ProviderUsageHook>,
    pub record_execution_trace: Option<super::engine_bridge::ExecutionTraceHook>,
    pub record_phase_outcome: Option<super::engine_bridge::PhaseOutcomeHook>,
    pub record_auxiliary_usage: Option<super::engine_bridge::ProviderUsageHook>,
}

#[cfg(any(test, feature = "test-hooks"))]
pub type HandleMessageHook =
    Rc<dyn Fn(IncomingMessage) -> LocalFuture<'static, Result<(), AppError>>>;

fn not_ported(name: &str) -> ! {
    panic!("W8-AG2: Orchestrator.{name} is not ported yet")
}

impl Orchestrator {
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

    pub(crate) fn record_in_run_trajectory_credit(
        &self,
        _credit: TrajectoryCredit,
    ) -> Result<(), AppError> {
        not_ported("recordInRunTrajectoryCredit")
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

    pub(crate) fn emit_tool_result(
        &self,
        _chat_id: &str,
        _call: &ToolCall,
        _result: &ToolResult,
        _error_signature: Option<&ErrorSignature>,
    ) {
        not_ported("emitToolResult")
    }
}
