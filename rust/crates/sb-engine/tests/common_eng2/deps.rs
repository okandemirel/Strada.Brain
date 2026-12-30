//! One `ReflectionDeps` whose collaborators are closures a test sets.
#![allow(clippy::type_complexity)]

use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::TaskClassification;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::tasks::types::TaskProgressSignal;
use sb_contracts::traits::TaskControl;
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::accounting::{AccountingDeps, MetricsRecording, PhaseRecorder};
use sb_engine::agent_core::engine::budget::BudgetDeps;
use sb_engine::agent_core::engine::engine_deps::RoutingContextSource;
use sb_engine::agent_core::engine::reflection::{
    AutonomyCheck, ProactiveDecomposition, ReactiveDecomposition, ReflectionDeps, TaskContextView,
};
use sb_engine::agent_core::engine::render::{ProfileStore, RenderDeps};
use sb_engine::agent_core::engine::review::{EngineClassifier, ReviewDeps};
use sb_engine::agent_core::engine::synthesis::{EngineProviderManager, SynthesisDeps};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_providers::agents::providers::selection::model_selector::PickedProviders;
use sb_session::agents::orchestrator_session_manager::SessionManager;
use sb_turn::agents::orchestrator_clarification::ClarificationContext;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    InterventionDeps, SynthesisParams,
};
use sb_turn::agents::orchestrator_supervisor_routing::accounting::{
    UsageMetrics, UsageRateLimiter,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    RoutingProviders, SupervisorRoutingContext, TaskClassifying,
};
use sb_turn::agents::orchestrator_write_gate::ChatWork;

use super::provider;

pub struct NoProviders;
impl PickedProviders for NoProviders {}
impl RoutingProviders for NoProviders {
    fn get_provider(
        &self,
        _key: &str,
    ) -> Result<Rc<dyn sb_contracts::agents::providers::provider_interface::IAIProvider>, AppError>
    {
        Ok(provider("none"))
    }
}
impl EngineProviderManager for NoProviders {}

struct NoTask;
impl TaskClassifying for NoTask {
    fn classify(&self, _prompt: &str) -> TaskClassification {
        unreachable!("the strategy is fixed")
    }
}

pub fn routing() -> SupervisorRoutingContext {
    SupervisorRoutingContext {
        provider_manager: Rc::new(NoProviders),
        provider_router: None,
        model_intelligence: None,
        metrics: None,
        rate_limiter: None,
        task_classifier: Rc::new(NoTask),
        health: sb_providers::agents::providers::provider_health::ProviderHealthRegistry::new(
            Default::default(),
            Default::default(),
        ),
    }
}

/// `budget_deps` of a deps object whose budget nothing reads.
pub fn budget() -> BudgetDeps {
    BudgetDeps {
        unified_budget_manager: Rc::new(|| None),
        task_config: sb_config::config::config_types::types::tasks::TaskConfig {
            concurrency_limit: 1.0,
            message_burst_window_ms: 0.0,
            message_burst_max_messages: 1.0,
            interactive_max_iterations: 1.0,
            interactive_token_budget: -1.0,
            background_epoch_max_iterations: 1.0,
            background_auto_continue: false,
            interactive_auto_continue: false,
            background_max_epochs: 0.0,
        },
        max_iterations: None,
        stream_initial_timeout_ms: 1.0,
        stream_stall_timeout_ms: 1.0,
    }
}

pub struct MockDeps {
    pub session_manager: Rc<SessionManager>,
    pub router: Option<Rc<dyn PhaseRecorder>>,
    pub provider_manager: Rc<dyn EngineProviderManager>,
    pub classify: Rc<dyn Fn(&str) -> TaskClassification>,
    pub system_prompt: JsString,
    pub progress_assessment: bool,
    pub task_manager: Option<Rc<dyn TaskControl>>,
    pub dm: Option<Rc<dyn AutonomyCheck>>,
    pub task_context: Option<TaskContextView>,
    pub require_plan_review: Rc<dyn Fn(&str, &str, &JsString, &str) -> Result<(), AppError>>,
    pub intervention:
        Rc<dyn Fn(Rc<dyn Fn() -> JsString>) -> Result<Rc<dyn InterventionDeps>, AppError>>,
    pub signal: Rc<
        dyn Fn(
            &JsString,
            &JsString,
            TaskProgressSignal,
            Option<ProgressLanguage>,
        ) -> Result<TaskProgressSignal, AppError>,
    >,
    pub clarification: Rc<dyn Fn() -> Result<ClarificationContext, AppError>>,
    pub synthesize: Rc<dyn Fn(SynthesisParams) -> LocalFuture<'static, Result<JsString, AppError>>>,
    pub proactive:
        Rc<dyn Fn(ProactiveDecomposition) -> LocalFuture<'static, Result<AgentState, AppError>>>,
    pub reactive: Rc<dyn Fn(ReactiveDecomposition) -> LocalFuture<'static, Result<(), AppError>>>,
    pub chat_work: ChatWork,
}

impl RoutingContextSource for MockDeps {
    fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext {
        routing()
    }
}

impl AccountingDeps for MockDeps {
    fn resolve_task_run_id(&self, _chat: Option<&str>, explicit: Option<&str>) -> Option<String> {
        explicit
            .map(str::to_owned)
            .or_else(|| Some("run-1".to_owned()))
    }
    fn provider_router(&self) -> Option<Rc<dyn PhaseRecorder>> {
        self.router.clone()
    }
    fn metrics_recorder(&self) -> Option<Rc<dyn MetricsRecording>> {
        None
    }
    fn metrics(&self) -> Option<Rc<dyn UsageMetrics>> {
        None
    }
    fn rate_limiter(&self) -> Option<Rc<dyn UsageRateLimiter>> {
        None
    }
}

impl SynthesisDeps for MockDeps {
    fn provider_manager(&self) -> Rc<dyn EngineProviderManager> {
        Rc::clone(&self.provider_manager)
    }
}

struct Classifier(Rc<dyn Fn(&str) -> TaskClassification>);
impl EngineClassifier for Classifier {
    fn classify(&self, prompt: &str) -> TaskClassification {
        (self.0)(prompt)
    }
    fn classify_tool_call(&self, tool: &str) -> TaskClassification {
        (self.0)(tool)
    }
}

impl ReviewDeps for MockDeps {
    fn system_prompt(&self) -> JsString {
        self.system_prompt.clone()
    }
    fn task_classifier(&self) -> Rc<dyn EngineClassifier> {
        Rc::new(Classifier(Rc::clone(&self.classify)))
    }
}

impl RenderDeps for MockDeps {
    fn budget_deps(&self) -> BudgetDeps {
        budget()
    }
    fn session_manager(&self) -> Rc<SessionManager> {
        Rc::clone(&self.session_manager)
    }
    fn user_profile_store(&self) -> Option<Rc<dyn ProfileStore>> {
        None
    }
    fn default_language(&self) -> String {
        "en".to_owned()
    }
}

impl ReflectionDeps for MockDeps {
    fn progress_assessment_enabled(&self) -> bool {
        self.progress_assessment
    }
    fn task_manager(&self) -> Option<Rc<dyn TaskControl>> {
        self.task_manager.clone()
    }
    fn dm_policy(&self) -> Option<Rc<dyn AutonomyCheck>> {
        self.dm.clone()
    }
    fn get_task_execution_context(&self) -> Option<TaskContextView> {
        self.task_context.clone()
    }
    fn require_plan_review(
        &self,
        chat_id: &str,
        reason: &str,
        plan_text: &JsString,
        requested_by: &str,
    ) -> Result<(), AppError> {
        (self.require_plan_review)(chat_id, reason, plan_text, requested_by)
    }
    fn build_intervention_deps(
        &self,
        system_prompt: Rc<dyn Fn() -> JsString>,
    ) -> Result<Rc<dyn InterventionDeps>, AppError> {
        (self.intervention)(system_prompt)
    }
    fn build_structured_progress_signal(
        &self,
        prompt: &JsString,
        title: &JsString,
        signal: TaskProgressSignal,
        language: Option<ProgressLanguage>,
    ) -> Result<TaskProgressSignal, AppError> {
        (self.signal)(prompt, title, signal, language)
    }
    fn get_clarification_context(&self) -> Result<ClarificationContext, AppError> {
        (self.clarification)()
    }
    fn synthesize_user_facing_response(
        &self,
        params: SynthesisParams,
    ) -> LocalFuture<'static, Result<JsString, AppError>> {
        (self.synthesize)(params)
    }
    fn run_proactive_goal_decomposition(
        &self,
        opts: ProactiveDecomposition,
    ) -> LocalFuture<'static, Result<AgentState, AppError>> {
        (self.proactive)(opts)
    }
    fn run_reactive_goal_decomposition(
        &self,
        opts: ReactiveDecomposition,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        (self.reactive)(opts)
    }
    fn chat_work(&self) -> ChatWork {
        Rc::clone(&self.chat_work)
    }
}
