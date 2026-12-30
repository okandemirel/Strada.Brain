//! What the class hands to the engine: `new AgentEngine({ .. })` of the constructor, as the
//! engine's dependency traits. `createAgentCorePort` of the second half is
//! `create_agent_core_port(Rc::new(EngineShell(self)))`; the class holds no port, so the two make
//! no cycle.

use std::rc::Rc;

use sb_config::config::config_types::ConsensusMode;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agent_core::routing::routing_types::TaskClassification;
use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState};
use sb_contracts::agents::providers::provider_core_interface::{
    ToolCall, ToolDefinition, ToolResult,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::learning::error_signature::ErrorSignature;
use sb_contracts::learning::feedback::response_attribution::RunResponse;
use sb_contracts::tasks::types::TaskProgressSignal;
use sb_contracts::traits::{ErrorLessons, MonitorSink, TaskControl};
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::accounting::{AccountingDeps, MetricsRecording, PhaseRecorder};
use sb_engine::agent_core::engine::budget::BudgetDeps;
use sb_engine::agent_core::engine::engine_deps::{
    EngineRunContext, RoutingContextSource, ToolExecutionMode,
};
use sb_engine::agent_core::engine::port::{PortDeps, TaskExecutionContext, TrajectoryCredit};
use sb_engine::agent_core::engine::prepare_iteration::PrepareIterationDeps;
use sb_engine::agent_core::engine::reflection::{
    AutonomyCheck, ProactiveDecomposition, ReactiveDecomposition, ReflectionDeps, TaskContextView,
};
use sb_engine::agent_core::engine::render::{ProfileStore, RenderDeps};
use sb_engine::agent_core::engine::review::{EngineClassifier, ReviewDeps};
use sb_engine::agent_core::engine::setup::{
    LoopThresholds, SessionInstinctIds, SetupDeps, SetupProfileStore, VaultList,
};
use sb_engine::agent_core::engine::synthesis::{EngineProviderManager, SynthesisDeps};
use sb_engine::agent_core::engine::tool_turn::{PlainLoopStep, ToolTurnDeps};
use sb_engine::agent_core::runner::agent_runner::AgentRunResult;
use sb_engine::agent_core::runner::orchestrator_port::{
    AgentRunSetupInput, BudgetCheckpointParams, EpochCheckpointParams,
};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_kernel::agent_core::model::model_gateway::ModelGateway;
use sb_learning::agents::instinct_retriever::InstinctRetriever;
use sb_learning::learning::pipeline::learning_pipeline::run_credit::{
    GuidanceShown, TerminalVerdict,
};
use sb_prompt::agents::context::strada_knowledge::prompt_sections::vault::{
    ContractVault, ProjectVault,
};
use sb_prompt::agents::orchestrator_context_builder::collaborators::ContextBuilderDeps;
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_knowledge::ModelIntelligenceLookup;
use sb_providers::agents::providers::selection::task_aware_provider::TaskAwareOptions;
use sb_rt::{start, yield_now};
use sb_session::agents::orchestrator_session_manager::{SessionManager, SessionRef};
use sb_turn::agents::orchestrator_clarification::ClarificationContext;
use sb_turn::agents::orchestrator_consensus::Consulting;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    InterventionDeps, SynthesisParams, ToolExecutionOptions, UsageHandler,
};
use sb_turn::agents::orchestrator_loop_shared::Estimating;
use sb_turn::agents::orchestrator_supervisor_routing::accounting::{
    UsageMetrics, UsageRateLimiter,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    SupervisorExecutionStrategy, SupervisorRoutingContext,
};
use sb_turn::agents::orchestrator_write_gate::ChatWork;
use sb_values::agents::resilience_messages::MessageKey;
use sb_verify::agents::autonomy::control_loop_tracker::ToolMetadata;

use super::Orchestrator;
use super::engine_bridge::random_uuid;
use super::recovery::CheckpointParams;
use super::run_scope;
use crate::error::AgentError;

/// The class as the engine sees it.
#[derive(Clone)]
pub struct EngineShell(pub Rc<Orchestrator>);

fn app(error: AgentError) -> AppError {
    error.into_app_error()
}

fn ready<T: 'static>(value: Result<T, AppError>) -> LocalFuture<'static, Result<T, AppError>> {
    Box::pin(std::future::ready(value))
}

impl RoutingContextSource for Orchestrator {
    fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext {
        Orchestrator::get_supervisor_routing_context(self)
    }
}

/// The slice the accounting reads, which the class needs without a handle to itself.
impl AccountingDeps for Orchestrator {
    fn resolve_task_run_id(
        &self,
        chat_id: Option<&str>,
        explicit_task_run_id: Option<&str>,
    ) -> Option<String> {
        Orchestrator::resolve_task_run_id(self, chat_id, explicit_task_run_id)
    }

    fn provider_router(&self) -> Option<Rc<dyn PhaseRecorder>> {
        self.provider_router
            .clone()
            .map(|r| r as Rc<dyn PhaseRecorder>)
    }

    fn metrics_recorder(&self) -> Option<Rc<dyn MetricsRecording>> {
        self.metrics_recorder
            .clone()
            .map(|r| r as Rc<dyn MetricsRecording>)
    }

    fn metrics(&self) -> Option<Rc<dyn UsageMetrics>> {
        self.metrics.clone().map(|m| m as Rc<dyn UsageMetrics>)
    }

    fn rate_limiter(&self) -> Option<Rc<dyn UsageRateLimiter>> {
        self.rate_limiter
            .clone()
            .map(|l| l as Rc<dyn UsageRateLimiter>)
    }
}

impl RoutingContextSource for EngineShell {
    fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext {
        self.0.get_supervisor_routing_context()
    }
}

impl AccountingDeps for EngineShell {
    fn resolve_task_run_id(
        &self,
        chat_id: Option<&str>,
        explicit_task_run_id: Option<&str>,
    ) -> Option<String> {
        self.0.resolve_task_run_id(chat_id, explicit_task_run_id)
    }

    fn provider_router(&self) -> Option<Rc<dyn PhaseRecorder>> {
        AccountingDeps::provider_router(&*self.0)
    }

    fn metrics_recorder(&self) -> Option<Rc<dyn MetricsRecording>> {
        AccountingDeps::metrics_recorder(&*self.0)
    }

    fn metrics(&self) -> Option<Rc<dyn UsageMetrics>> {
        AccountingDeps::metrics(&*self.0)
    }

    fn rate_limiter(&self) -> Option<Rc<dyn UsageRateLimiter>> {
        AccountingDeps::rate_limiter(&*self.0)
    }
}

impl SynthesisDeps for EngineShell {
    fn provider_manager(&self) -> Rc<dyn EngineProviderManager> {
        self.0.provider_manager.clone()
    }
}

impl PrepareIterationDeps for EngineShell {
    fn build_worker_tool_definitions(
        &self,
        _task: &TaskClassification,
    ) -> Result<Vec<ToolDefinition>, AppError> {
        self.0.build_worker_tool_definitions().map_err(app)
    }
}

impl RenderDeps for EngineShell {
    fn budget_deps(&self) -> BudgetDeps {
        self.0.budget_deps()
    }

    fn session_manager(&self) -> Rc<SessionManager> {
        self.0.session_manager.clone()
    }

    fn user_profile_store(&self) -> Option<Rc<dyn ProfileStore>> {
        self.0
            .user_profile_store
            .clone()
            .map(|s| s as Rc<dyn ProfileStore>)
    }

    fn default_language(&self) -> String {
        self.0.default_language.clone()
    }

    fn run_response(&self, chat_id: &str) -> Result<Option<RunResponse>, AppError> {
        self.0.build_run_response(chat_id)
    }
}

impl ReviewDeps for EngineShell {
    fn system_prompt(&self) -> JsString {
        self.0.current_system_prompt()
    }

    fn task_classifier(&self) -> Rc<dyn EngineClassifier> {
        // The class's classifier keeps no state.
        Rc::new(sb_kernel::agent_core::routing::task_classifier::TaskClassifier)
    }

    fn on_usage(&self) -> Option<UsageHandler> {
        self.0.on_usage.clone()
    }

    fn streaming_enabled(&self) -> Option<bool> {
        Some(self.0.streaming_enabled)
    }
}

impl ReflectionDeps for EngineShell {
    fn progress_assessment_enabled(&self) -> bool {
        self.0.progress_assessment_enabled
    }

    fn task_manager(&self) -> Option<Rc<dyn TaskControl>> {
        self.0.task_manager.borrow().clone()
    }

    fn dm_policy(&self) -> Option<Rc<dyn AutonomyCheck>> {
        Some(self.0.dm_policy.clone())
    }

    fn get_task_execution_context(&self) -> Option<TaskContextView> {
        self.0
            .get_task_execution_context()
            .map(|c| TaskContextView {
                identity_key: c.identity_key.clone(),
                task_run_id: c.task_run_id.clone(),
            })
    }

    fn require_plan_review(
        &self,
        chat_id: &str,
        reason: &str,
        plan_text: &JsString,
        requested_by: &str,
    ) -> Result<(), AppError> {
        self.0
            .interaction_policy
            .0
            .borrow_mut()
            .require_plan_review(
                chat_id,
                &JsString::from(reason),
                Some(plan_text),
                requested_by,
            );
        Ok(())
    }

    fn build_intervention_deps(
        &self,
        system_prompt: Rc<dyn Fn() -> JsString>,
    ) -> Result<Rc<dyn InterventionDeps>, AppError> {
        Ok(self.0.build_intervention_deps(Some(system_prompt)))
    }

    fn build_structured_progress_signal(
        &self,
        prompt: &JsString,
        title: &JsString,
        signal: TaskProgressSignal,
        language: Option<ProgressLanguage>,
    ) -> Result<TaskProgressSignal, AppError> {
        self.0
            .build_structured_progress_signal(prompt, title, signal, language)
    }

    fn get_clarification_context(&self) -> Result<ClarificationContext, AppError> {
        Ok(self.0.get_clarification_context())
    }

    fn synthesize_user_facing_response(
        &self,
        params: SynthesisParams,
    ) -> LocalFuture<'static, Result<JsString, AppError>> {
        Box::pin(self.0.clone().synthesize_user_facing_response(params))
    }

    fn run_proactive_goal_decomposition(
        &self,
        opts: ProactiveDecomposition,
    ) -> LocalFuture<'static, Result<AgentState, AppError>> {
        self.0.run_proactive_goal_decomposition(opts)
    }

    fn run_reactive_goal_decomposition(
        &self,
        opts: ReactiveDecomposition,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.0.run_reactive_goal_decomposition(opts)
    }

    fn chat_work(&self) -> ChatWork {
        let this = self.0.clone();
        // The store the run's scope was opened with, read when the write gate asks.
        Rc::new(move || (this.chat_write_host().map_err(app)?.chat_work)())
    }
}

impl SetupDeps for EngineShell {
    fn provider_health(&self) -> ProviderHealthRegistry {
        self.0.provider_health.clone()
    }

    fn setup_profile_store(&self) -> Option<Rc<dyn SetupProfileStore>> {
        self.0
            .user_profile_store
            .clone()
            .map(|s| s as Rc<dyn SetupProfileStore>)
    }

    fn soul_loader(&self) -> Option<Rc<SoulLoader>> {
        self.0.soul_loader.clone()
    }

    fn vault_registry(&self) -> Option<VaultList> {
        let registry = self.0.vault_registry.clone()?;
        Some(Rc::new(move || {
            registry
                .registered()
                .into_iter()
                .map(|v| Rc::new(ContractVault(v)) as Rc<dyn ProjectVault>)
                .collect()
        }))
    }

    fn embedding_provider(&self) -> Option<Rc<dyn sb_contracts::rag::traits::IEmbeddingProvider>> {
        self.0.embedding_provider.clone()
    }

    fn instinct_retriever(&self) -> Option<InstinctRetriever> {
        self.0.instinct_retriever.as_deref().cloned()
    }

    fn model_intelligence(&self) -> Option<Rc<dyn ModelIntelligenceLookup>> {
        self.0.model_intelligence.clone()
    }

    fn autonomous_default_enabled(&self) -> bool {
        self.0.autonomous_default_enabled
    }

    fn autonomous_default_hours(&self) -> f64 {
        self.0.autonomous_default_hours
    }

    fn conformance_enabled(&self) -> Option<bool> {
        self.0.conformance_enabled
    }

    fn conformance_framework_paths_only(&self) -> Option<bool> {
        self.0.conformance_framework_paths_only
    }

    fn loop_thresholds(&self) -> LoopThresholds {
        LoopThresholds {
            fingerprint_threshold: self.0.loop_fingerprint_threshold,
            fingerprint_window: self.0.loop_fingerprint_window,
            density_threshold: self.0.loop_density_threshold,
            density_window: self.0.loop_density_window,
            max_recovery_episodes: self.0.loop_max_recovery_episodes,
            stale_analysis_threshold: self.0.loop_stale_analysis_threshold,
            hard_cap_replan: self.0.loop_hard_cap_replan,
            hard_cap_block: self.0.loop_hard_cap_block,
        }
    }

    fn current_session_instinct_ids(&self) -> SessionInstinctIds {
        self.0.current_session_instinct_ids.clone()
    }

    fn monitor_lifecycle(&self) -> Option<Rc<dyn MonitorSink>> {
        self.0.monitor_lifecycle.borrow().clone()
    }

    fn strada_deps(&self) -> Option<StradaDepsStatus> {
        self.0.strada_deps.borrow().clone()
    }

    fn project_path(&self) -> Option<String> {
        Some(self.0.project_path.clone())
    }

    fn get_context_builder_context(&self) -> Rc<ContextBuilderDeps> {
        Rc::new(
            self.0
                .context_builder_deps_with(self.0.current_system_prompt()),
        )
    }

    fn live_tool_read_only(&self) -> Option<ToolMetadata> {
        let this = self.0.clone();
        Some(Box::new(move |name| {
            let held = this.tool_metadata_by_name.borrow();
            held.get(name).and_then(|m| m.read_only)
        }))
    }

    fn build_fresh_run_session(
        &self,
        request: &AgentRunSetupInput,
        query_text: &JsString,
        supports_vision: bool,
    ) -> Result<SessionRef, AppError> {
        self.0
            .build_fresh_run_session(request, query_text, supports_vision)
    }

    fn build_fixed_supervisor_execution_strategy(
        &self,
        prompt: &JsString,
        identity_key: &str,
        provider_name: &str,
        model_id: Option<&str>,
        provider: Rc<dyn IAIProvider>,
    ) -> Result<SupervisorExecutionStrategy, AppError> {
        self.0.build_fixed_supervisor_execution_strategy(
            &prompt.to_string_lossy(),
            identity_key,
            provider_name,
            model_id,
            provider,
        )
    }

    fn maybe_update_user_profile_from_prompt(
        &self,
        chat_id: String,
        identity_key: String,
        query_text: JsString,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.0.maybe_update_user_profile_from_prompt(
            chat_id,
            identity_key,
            query_text,
            user_id,
            channel_type,
        )
    }

    fn settle_run_response(
        &self,
        chat_id: &str,
        tool_exec_mode: ToolExecutionMode,
    ) -> Result<(), AppError> {
        self.0.settle_run_response(chat_id, tool_exec_mode)
    }

    fn note_guidance_shown(
        &self,
        chat_id: &str,
        instinct_ids: &[String],
        task_run_id: Option<&str>,
    ) -> Result<(), AppError> {
        if let Some(pipeline) = &self.0.learning_pipeline {
            pipeline.note_guidance_shown(&GuidanceShown {
                session_id: chat_id.to_owned(),
                task_run_id: task_run_id.filter(|id| !id.is_empty()).map(str::to_owned),
                instinct_ids: instinct_ids.to_vec(),
                ..GuidanceShown::default()
            });
        }
        Ok(())
    }

    fn error_learning_hooks(&self) -> Option<Rc<dyn ErrorLessons>> {
        self.0.error_learning_hooks.clone()
    }

    fn clear_run_instinct_credits(
        &self,
        chat_id: &str,
        success: Option<bool>,
        task_run_id: Option<&str>,
    ) -> Result<(), AppError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = &self.0.test_hooks.clear_run_instinct_credits {
            hook(chat_id, success, task_run_id);
        }
        let Some(pipeline) = &self.0.learning_pipeline else {
            return Ok(());
        };
        let terminal = success.map(|success| TerminalVerdict {
            success,
            verdict_score: None,
        });
        pipeline
            .clear_run_instinct_credits(chat_id, terminal, task_run_id)
            .map_err(|e| AppError::new(e.to_string()))
    }
}

impl ToolTurnDeps for EngineShell {
    fn consensus_manager(&self) -> Option<Rc<dyn Consulting>> {
        self.0
            .consensus_manager
            .clone()
            .map(|m| m as Rc<dyn Consulting>)
    }

    fn consensus_mode(&self) -> ConsensusMode {
        // Read only where there is a manager.
        self.0
            .consensus_manager
            .as_ref()
            .map_or(ConsensusMode::Auto, |m| m.mode())
    }

    fn confidence_estimator(&self) -> Option<Rc<dyn Estimating>> {
        self.0
            .confidence_estimator
            .clone()
            .map(|e| e as Rc<dyn Estimating>)
    }

    fn execute_tool_calls(
        &self,
        chat_id: String,
        tool_calls: Vec<ToolCall>,
        options: ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>> {
        self.0.execute_tool_calls(chat_id, tool_calls, options)
    }

    fn emit_tool_result(
        &self,
        chat_id: &str,
        call: &ToolCall,
        result: &ToolResult,
        error_signature: Option<&ErrorSignature>,
    ) {
        self.0
            .emit_tool_result(chat_id, call, result, error_signature);
    }

    fn build_tool_batch_progress_signal(
        &self,
        prompt: &JsString,
        title: &JsString,
        tool_calls: &[ToolCall],
        language: ProgressLanguage,
    ) -> Result<TaskProgressSignal, AppError> {
        self.0
            .build_tool_batch_progress_signal(prompt, title, tool_calls, language)
    }

    fn emit_plain_loop_step(&self, step: PlainLoopStep) -> Result<(), AppError> {
        let lifecycle = self.0.monitor_lifecycle.borrow().clone();
        match lifecycle {
            Some(lifecycle) => lifecycle.step_batch(
                step.conversation_scope,
                step.batch_index,
                step.tool_label,
                step.monitor_scope,
                Some(step.prior_batch_failed),
            ),
            None => Ok(()),
        }
    }
}

impl PortDeps for EngineShell {
    fn settle_goal_tree(
        &self,
        conversation_scope: &str,
        status: TerminalStatus,
    ) -> Result<(), AppError> {
        let status = match status {
            TerminalStatus::Completed => "completed",
            TerminalStatus::Failed => "failed",
            TerminalStatus::Blocked => "blocked",
        };
        self.0
            .settle_goal_tree(conversation_scope, status)
            .map_err(app)
    }

    fn build_task_aware_provider(
        &self,
        primary_name: &str,
        task: &TaskClassification,
        phase: AgentPhase,
        options: TaskAwareOptions,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        self.0
            .build_task_aware_provider(primary_name, task, phase, options)
    }

    fn maybe_compact_session(
        &self,
        session: &SessionRef,
        provider_name: &str,
        model_id: Option<&str>,
        system_prompt: &JsString,
        tool_chars: f64,
    ) -> Result<(), AppError> {
        self.0
            .maybe_compact_session(session, provider_name, model_id, system_prompt, tool_chars)
    }

    fn save_budget_exceeded_checkpoint(
        &self,
        params: BudgetCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let checkpoint = CheckpointParams {
            task_id: params.task_id,
            chat_id: params.chat_id,
            user_id: params.user_id,
            channel_type: params.channel_type,
            conversation_id: params.conversation_id,
            last_user_message: params.last_user_message,
            touched_files: params
                .touched_files
                .iter()
                .map(|f| JsString::from(f.as_str()))
                .collect(),
        };
        Box::pin(self.0.clone().save_budget_exceeded_checkpoint(
            checkpoint,
            params.used,
            params.budget,
        ))
    }

    fn save_rolling_checkpoint(
        &self,
        params: EpochCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let checkpoint = CheckpointParams {
            task_id: params.task_id,
            chat_id: params.chat_id,
            user_id: params.user_id,
            channel_type: params.channel_type,
            conversation_id: params.conversation_id,
            last_user_message: params.last_user_message,
            touched_files: params.touched_files,
        };
        Box::pin(self.0.clone().save_rolling_checkpoint(checkpoint))
    }

    /// `async (taskId) => this.checkpointStore?.clear(taskId)`: a promise with or without a store.
    fn clear_run_checkpoint(
        &self,
        task_id: String,
    ) -> Option<LocalFuture<'static, Result<(), AppError>>> {
        let store = self.0.checkpoint_store.borrow().clone();
        let Some(store) = store else {
            return Some(ready(Ok(())));
        };
        let cleared = start(async move { store.clear(&JsString::from(task_id.as_str())).await });
        Some(Box::pin(async move {
            let cleared = cleared.await;
            // The async arrow adopts the store's promise.
            yield_now().await;
            yield_now().await;
            cleared.map_err(|e| AppError {
                name: e.name().into(),
                ..AppError::new(e.message())
            })
        }))
    }

    fn with_task_execution_context(
        &self,
        context: TaskExecutionContext,
        run: LocalFuture<'static, Result<AgentRunResult, AppError>>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>> {
        let context = run_scope::TaskExecutionContext {
            chat_id: context.chat_id,
            conversation_id: context.conversation_id,
            user_id: context.user_id,
            identity_key: Some(context.identity_key),
            task_run_id: Some(context.task_run_id),
            answering: None,
            delegated: context.delegated,
        };
        let this = self.0.clone();
        Box::pin(async move {
            start(this.with_task_execution_context(context, || async move {
                run.await.map_err(AgentError::from)
            }))
            .await
            .map_err(app)
        })
    }

    fn port_on_epoch_rollover(
        &self,
        continued: bool,
        epoch: f64,
        agent_state: &AgentState,
        run_ctx: &EngineRunContext,
    ) -> Result<(), AppError> {
        self.0
            .port_on_epoch_rollover(continued, epoch, agent_state, run_ctx)
    }

    fn record_in_run_trajectory_credit(&self, credit: TrajectoryCredit) -> Result<(), AppError> {
        self.0.record_in_run_trajectory_credit(credit)
    }

    fn map_terminal_reason_to_message_key(
        &self,
        reason: Option<&str>,
        status: TerminalStatus,
    ) -> Option<MessageKey> {
        self.0
            .map_terminal_reason_to_message_key(reason, Some(status))
    }

    fn create_gateway(&self) -> Rc<ModelGateway> {
        self.0.create_gateway()
    }

    fn random_uuid(&self) -> String {
        random_uuid()
    }

    fn phase_refuses(&self, tool_name: &str, phase: AgentPhase) -> bool {
        self.0.phase_refuses(tool_name, phase)
    }
}
