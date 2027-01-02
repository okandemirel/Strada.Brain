//! What the tool-turn cases share: one stand-in for every engine dependency, a run context built
//! from the real autonomy bundle, and the call of the tool turn.
#![allow(dead_code, clippy::unwrap_used, clippy::too_many_lines)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_config::config::config_types::ConsensusMode;
use sb_config::config::config_types::types::tasks::{
    EscalationPolicy, InteractionConfig, InteractionMode, TaskConfig,
};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agent_core::control::run_clock::RunClockView;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionTrace, PhaseOutcome, TaskClassification,
};
use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
use sb_contracts::agents::agent_state::{
    AgentPhase, AgentState, create_initial_state, transition_phase,
};
use sb_contracts::agents::providers::provider_core_interface::{
    ToolCall, ToolDefinition, ToolResult,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::tasks::types::TaskProgressSignal;
use sb_contracts::traits::{MonitorSink, ParentRun, TaskControl};
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::accounting::{AccountingDeps, MetricsRecording, PhaseRecorder};
use sb_engine::agent_core::engine::budget::BudgetDeps;
use sb_engine::agent_core::engine::engine_deps::{EngineRunContext, RoutingContextSource};
use sb_engine::agent_core::engine::port::{PortDeps, TaskExecutionContext, TrajectoryCredit};
use sb_engine::agent_core::engine::prepare_iteration::PrepareIterationDeps;
use sb_engine::agent_core::engine::reflection::{
    AutonomyCheck, ProactiveDecomposition, ReactiveDecomposition, ReflectionDeps, TaskContextView,
};
use sb_engine::agent_core::engine::render::{ProfileStore, RenderDeps};
use sb_engine::agent_core::engine::review::{EngineClassifier, ReviewDeps};
use sb_engine::agent_core::engine::setup::{SessionInstinctIds, SetupDeps, SetupProfileStore};
use sb_engine::agent_core::engine::synthesis::{EngineProviderManager, SynthesisDeps};
use sb_engine::agent_core::engine::tool_turn::{PlainLoopStep, ToolTurnDeps, execute};
use sb_engine::agent_core::runner::agent_runner::{AgentRunResult, ParentRunScope};
use sb_engine::agent_core::runner::orchestrator_port::*;
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::control::budget::create_budget;
use sb_kernel::agent_core::engine::phase_write_access::{PhaseCallSplit, all_calls_run};
use sb_kernel::agent_core::model::model_gateway::ModelGateway;
use sb_learning::agents::instinct_retriever::InstinctRetriever;
use sb_prompt::agents::orchestrator_context_builder::collaborators::ContextBuilderDeps;
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::selection::model_selector::{
    ActiveInfo, AvailableProvider, PickedProviders,
};
use sb_providers::agents::providers::selection::task_aware_provider::TaskAwareOptions;
use sb_rt::AbortController;
use sb_session::agents::message::{Message, message};
use sb_session::agents::orchestrator_session_manager::{Session, SessionManager, SessionRef};
use sb_turn::agents::orchestrator_autonomy_tracker::{
    CreateAutonomyBundleParams, create_autonomy_bundle,
};
use sb_turn::agents::orchestrator_clarification::ClarificationContext;
use sb_turn::agents::orchestrator_consensus::Consulting;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    InterventionDeps, SynthesisParams, ToolExecutionOptions,
};
use sb_turn::agents::orchestrator_loop_shared::Estimating;
use sb_turn::agents::orchestrator_supervisor_routing::accounting::{
    UsageMetrics, UsageRateLimiter,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    RoutingProviders, SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRoutingContext,
    TaskClassifying,
};
use sb_turn::agents::orchestrator_write_gate::ChatWork;
use sb_values::agents::resilience_messages::MessageKey;

use crate::common_eng2::{self, provider};
use crate::common_w7t2::{Trace, World};

pub fn start_logger() {
    let path = std::env::temp_dir().join(format!("eng2-tool-turn-{}.log", std::process::id()));
    let _ = sb_log::create_logger("debug", &path.to_string_lossy());
}

pub fn value(text: &str) -> Value {
    Value::String(text.into())
}

pub fn input(members: &[(&str, &str)]) -> Value {
    Value::Object(
        members
            .iter()
            .map(|(k, v)| (*k, value(v)))
            .collect::<Object>(),
    )
}

pub fn call(id: &str, name: &str, members: &[(&str, &str)]) -> ToolCall {
    ToolCall {
        id: value(id),
        name: name.to_owned().into(),
        input: input(members),
        provider_metadata: None,
    }
}

pub fn result(call: &ToolCall, content: &str, is_error: Option<bool>) -> ToolResult {
    ToolResult {
        tool_call_id: call.id.clone(),
        content: content.into(),
        is_error,
        metadata: None,
    }
}

// ─── Routing and classification ──────────────────────────────────────────────

/// Every seat the manager lists, which also builds each by name.
pub struct Seats {
    pub seats: Vec<Rc<dyn IAIProvider>>,
}

impl PickedProviders for Seats {
    fn get_active_info(&self, _key: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(self.seats.first().map(|seat| ActiveInfo {
            provider_name: Some(seat.name()),
            model: Some("m".to_owned()),
            selection_mode: None,
        }))
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(self
            .seats
            .iter()
            .map(|seat| AvailableProvider {
                name: seat.name(),
                default_model: None,
            })
            .collect())
    }
}
impl RoutingProviders for Seats {
    fn get_provider(&self, _key: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(self
            .seats
            .first()
            .cloned()
            .unwrap_or_else(|| provider("none")))
    }
    fn get_provider_by_name(
        &self,
        name: &str,
        _model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(self.seats.iter().find(|s| s.name() == name).cloned())
    }
    fn get_primary_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        self.get_provider_by_name(name, model)
    }
}
impl EngineProviderManager for Seats {}

struct Routed(Rc<dyn EngineClassifier>);
impl TaskClassifying for Routed {
    fn classify(&self, prompt: &str) -> TaskClassification {
        self.0.classify(prompt)
    }
}

struct Recorder;
impl PhaseRecorder for Recorder {
    fn record_execution_trace(&self, _trace: ExecutionTrace) -> Result<(), AppError> {
        Ok(())
    }
    fn record_phase_outcome(&self, _outcome: PhaseOutcome) -> Result<(), AppError> {
        Ok(())
    }
}

// ─── The dependencies ────────────────────────────────────────────────────────

pub type Executor = Box<dyn Fn(&[ToolCall]) -> Vec<ToolResult>>;
pub type Guidance = Box<dyn Fn(&str, &[String], Option<&str>)>;

pub struct Deps {
    pub session_manager: Rc<SessionManager>,
    pub executor: Executor,
    /// The calls and options of each execution.
    pub executed: RefCell<Vec<(Vec<ToolCall>, ToolExecutionOptions)>>,
    pub consensus: Option<Rc<dyn Consulting>>,
    pub consensus_mode: ConsensusMode,
    pub estimator: Option<Rc<dyn Estimating>>,
    pub router: bool,
    pub classifier: Rc<dyn EngineClassifier>,
    pub seats: Rc<Seats>,
    pub plain_steps: RefCell<Vec<PlainLoopStep>>,
    /// The calls of each progress signal asked for.
    pub progress_calls: RefCell<Vec<Vec<ToolCall>>>,
    /// Whether a progress signal is built; else the builder fails.
    pub progress: bool,
    pub instincts: SessionInstinctIds,
    pub task_run_id: Option<String>,
    pub guidance: Option<Guidance>,
    pub world: Rc<World>,
    pub scope: RefCell<Option<TaskExecutionContext>>,
    pub gateway: RefCell<Option<Rc<ModelGateway>>>,
    pub uuids: Cell<usize>,
    pub chat_work: ChatWork,
}

impl Deps {
    /// Every call succeeds with `ok`; no consensus, no progress signal.
    pub fn new() -> Self {
        start_logger();
        let channel = Rc::new(common_eng2::Channel::default());
        let spec = Value::Object(Object::new());
        let trace = Trace::new("<no-project>".to_owned(), "<kiln>".to_owned(), true);
        Self {
            session_manager: common_eng2::session_manager(channel),
            executor: Box::new(|calls| {
                calls.iter().map(|c| result(c, "ok", Some(false))).collect()
            }),
            executed: RefCell::default(),
            consensus: None,
            consensus_mode: ConsensusMode::Auto,
            estimator: None,
            router: false,
            classifier: Rc::new(sb_kernel::agent_core::routing::task_classifier::TaskClassifier),
            seats: Rc::new(Seats {
                seats: vec![provider("p")],
            }),
            plain_steps: RefCell::default(),
            progress_calls: RefCell::default(),
            progress: false,
            instincts: Rc::new(RefCell::new(LinkedHashMap::new())),
            task_run_id: None,
            guidance: None,
            world: World::new(spec, trace),
            scope: RefCell::new(None),
            gateway: RefCell::new(None),
            uuids: Cell::new(0),
            chat_work: Rc::new(|| Err(AppError::new("no chat work"))),
        }
    }

    pub fn answering(executor: impl Fn(&[ToolCall]) -> Vec<ToolResult> + 'static) -> Self {
        let mut deps = Self::new();
        deps.executor = Box::new(executor);
        deps
    }
}

impl RoutingContextSource for Deps {
    fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext {
        SupervisorRoutingContext {
            provider_manager: self.seats.clone(),
            provider_router: None,
            model_intelligence: None,
            metrics: None,
            rate_limiter: None,
            task_classifier: Rc::new(Routed(self.classifier.clone())),
            health: self.provider_health(),
        }
    }
}

impl AccountingDeps for Deps {
    fn resolve_task_run_id(&self, _chat: Option<&str>, explicit: Option<&str>) -> Option<String> {
        explicit
            .map(str::to_owned)
            .or_else(|| self.task_run_id.clone())
    }
    fn provider_router(&self) -> Option<Rc<dyn PhaseRecorder>> {
        self.router
            .then(|| Rc::new(Recorder) as Rc<dyn PhaseRecorder>)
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

impl SynthesisDeps for Deps {
    fn provider_manager(&self) -> Rc<dyn EngineProviderManager> {
        self.seats.clone()
    }
}

impl ReviewDeps for Deps {
    fn system_prompt(&self) -> JsString {
        "Test system prompt.".into()
    }
    fn task_classifier(&self) -> Rc<dyn EngineClassifier> {
        self.classifier.clone()
    }
}

impl RenderDeps for Deps {
    fn budget_deps(&self) -> BudgetDeps {
        BudgetDeps {
            unified_budget_manager: Rc::new(|| None),
            task_config: TaskConfig {
                concurrency_limit: 1.0,
                message_burst_window_ms: 0.0,
                message_burst_max_messages: 1.0,
                interactive_max_iterations: 20.0,
                interactive_token_budget: -1.0,
                background_epoch_max_iterations: 20.0,
                background_auto_continue: false,
                interactive_auto_continue: false,
                background_max_epochs: 1.0,
            },
            max_iterations: None,
            stream_initial_timeout_ms: 600_000.0,
            stream_stall_timeout_ms: 300_000.0,
        }
    }
    fn session_manager(&self) -> Rc<SessionManager> {
        self.session_manager.clone()
    }
    fn user_profile_store(&self) -> Option<Rc<dyn ProfileStore>> {
        None
    }
    fn default_language(&self) -> String {
        "en".to_owned()
    }
}

impl ReflectionDeps for Deps {
    fn progress_assessment_enabled(&self) -> bool {
        false
    }
    fn task_manager(&self) -> Option<Rc<dyn TaskControl>> {
        None
    }
    fn dm_policy(&self) -> Option<Rc<dyn AutonomyCheck>> {
        None
    }
    fn get_task_execution_context(&self) -> Option<TaskContextView> {
        let held = self.scope.borrow();
        match held.as_ref() {
            Some(c) => Some(TaskContextView {
                identity_key: Some(c.identity_key.clone()),
                task_run_id: Some(c.task_run_id.clone()),
            }),
            None => self.task_run_id.clone().map(|run| TaskContextView {
                identity_key: None,
                task_run_id: Some(run),
            }),
        }
    }
    fn require_plan_review(
        &self,
        _chat_id: &str,
        _reason: &str,
        _plan_text: &JsString,
        _requested_by: &str,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn build_intervention_deps(
        &self,
        _system_prompt: Rc<dyn Fn() -> JsString>,
    ) -> Result<Rc<dyn InterventionDeps>, AppError> {
        Ok(self.world.clone())
    }
    fn build_structured_progress_signal(
        &self,
        _prompt: &JsString,
        _title: &JsString,
        signal: TaskProgressSignal,
        _language: Option<ProgressLanguage>,
    ) -> Result<TaskProgressSignal, AppError> {
        Ok(signal)
    }
    fn get_clarification_context(&self) -> Result<ClarificationContext, AppError> {
        Ok(ClarificationContext {
            interaction_config: InteractionConfig {
                mode: InteractionMode::SilentFirst,
                heartbeat_after_ms: 1000.0,
                heartbeat_interval_ms: 1000.0,
                escalation_policy: EscalationPolicy::HardBlockersOnly,
            },
            tool_metadata_by_name: Rc::new(
                [("file_read".to_owned(), Some(true))].into_iter().collect(),
            ),
        })
    }
    fn synthesize_user_facing_response(
        &self,
        params: SynthesisParams,
    ) -> LocalFuture<'static, Result<JsString, AppError>> {
        InterventionDeps::synthesize_user_facing_response(self.world.as_ref(), params)
    }
    fn run_proactive_goal_decomposition(
        &self,
        o: ProactiveDecomposition,
    ) -> LocalFuture<'static, Result<AgentState, AppError>> {
        Box::pin(std::future::ready(Ok(o.agent_state)))
    }
    fn run_reactive_goal_decomposition(
        &self,
        _o: ReactiveDecomposition,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn chat_work(&self) -> ChatWork {
        self.chat_work.clone()
    }
}

impl SetupDeps for Deps {
    fn provider_health(&self) -> ProviderHealthRegistry {
        ProviderHealthRegistry::new(Default::default(), Default::default())
    }
    fn setup_profile_store(&self) -> Option<Rc<dyn SetupProfileStore>> {
        None
    }
    fn soul_loader(&self) -> Option<Rc<SoulLoader>> {
        None
    }
    fn instinct_retriever(&self) -> Option<InstinctRetriever> {
        None
    }
    fn autonomous_default_enabled(&self) -> bool {
        false
    }
    fn autonomous_default_hours(&self) -> f64 {
        24.0
    }
    fn current_session_instinct_ids(&self) -> SessionInstinctIds {
        self.instincts.clone()
    }
    fn monitor_lifecycle(&self) -> Option<Rc<dyn MonitorSink>> {
        None
    }
    fn strada_deps(&self) -> Option<StradaDepsStatus> {
        None
    }
    fn project_path(&self) -> Option<String> {
        Some("/tmp/test-project".to_owned())
    }
    fn get_context_builder_context(&self) -> Rc<ContextBuilderDeps> {
        Rc::new(ContextBuilderDeps {
            memory_manager: None,
            rag_pipeline: None,
            task_execution_store: None,
            soul_loader: None,
            dm_policy: None,
            active_goal_trees: Rc::default(),
            project_path: "/tmp/test-project".to_owned(),
            default_language: "en".to_owned(),
            system_prompt: "Test system prompt.".into(),
            task_classifier: Box::new(|prompt| {
                Ok(
                    sb_kernel::agent_core::routing::task_classifier::TaskClassifier
                        .classify(&prompt.to_string_lossy()),
                )
            }),
            tool_metadata_by_name: Default::default(),
            tool_definitions: Vec::new(),
            runtime_artifact_manager: None,
            trajectory_replay_retriever: None,
            get_task_execution_context: None,
            runtime_artifact_matches: None,
            build_worker_tool_definitions: None,
            skill_entries: None,
        })
    }
    fn build_fresh_run_session(
        &self,
        _request: &AgentRunSetupInput,
        query_text: &JsString,
        _supports_vision: bool,
    ) -> Result<SessionRef, AppError> {
        Ok(Rc::new(RefCell::new(Session {
            messages: vec![message("user", Value::String(query_text.clone()))],
            visible_messages: Some(Vec::new()),
            ..Session::default()
        })))
    }
    fn build_fixed_supervisor_execution_strategy(
        &self,
        _prompt: &JsString,
        _identity_key: &str,
        _provider_name: &str,
        _model_id: Option<&str>,
        _provider: Rc<dyn IAIProvider>,
    ) -> Result<SupervisorExecutionStrategy, AppError> {
        Err(AppError::new("no run is pinned"))
    }
    fn maybe_update_user_profile_from_prompt(
        &self,
        _chat_id: String,
        _identity_key: String,
        _query_text: JsString,
        _user_id: Option<String>,
        _channel_type: Option<String>,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn note_guidance_shown(
        &self,
        chat_id: &str,
        instinct_ids: &[String],
        task_run_id: Option<&str>,
    ) -> Result<(), AppError> {
        if let Some(seam) = &self.guidance {
            seam(chat_id, instinct_ids, task_run_id);
        }
        Ok(())
    }
    fn clear_run_instinct_credits(
        &self,
        _chat_id: &str,
        _success: Option<bool>,
        _task_run_id: Option<&str>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

impl ToolTurnDeps for Deps {
    fn consensus_manager(&self) -> Option<Rc<dyn Consulting>> {
        self.consensus.clone()
    }
    fn consensus_mode(&self) -> ConsensusMode {
        self.consensus_mode
    }
    fn confidence_estimator(&self) -> Option<Rc<dyn Estimating>> {
        self.estimator.clone()
    }
    fn execute_tool_calls(
        &self,
        _chat_id: String,
        tool_calls: Vec<ToolCall>,
        options: ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>> {
        let results = (self.executor)(&tool_calls);
        self.executed.borrow_mut().push((tool_calls, options));
        Box::pin(std::future::ready(Ok(results)))
    }
    fn emit_tool_result(
        &self,
        _chat_id: &str,
        _call: &ToolCall,
        _result: &ToolResult,
        _signature: Option<&sb_contracts::learning::error_signature::ErrorSignature>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn build_tool_batch_progress_signal(
        &self,
        _prompt: &JsString,
        _title: &JsString,
        tool_calls: &[ToolCall],
        _language: ProgressLanguage,
    ) -> Result<TaskProgressSignal, AppError> {
        self.progress_calls.borrow_mut().push(tool_calls.to_vec());
        if !self.progress {
            return Err(AppError::new("no signal"));
        }
        Ok(TaskProgressSignal {
            kind: sb_contracts::tasks::types::TaskProgressKind::Analysis,
            message: "working".into(),
            user_summary: None,
            reason: None,
            files: None,
            tool_names: None,
            delegation_type: None,
        })
    }
    fn emit_plain_loop_step(&self, step: PlainLoopStep) -> Result<(), AppError> {
        self.plain_steps.borrow_mut().push(step);
        Ok(())
    }
}

impl PrepareIterationDeps for Deps {
    fn build_worker_tool_definitions(
        &self,
        _task: &TaskClassification,
    ) -> Result<Vec<ToolDefinition>, AppError> {
        Ok(["file_read", "file_write", "shell_exec"]
            .iter()
            .map(|name| ToolDefinition {
                name: (*name).to_owned(),
                description: format!("Mock {name}"),
                input_schema: [
                    ("type", value("object")),
                    ("properties", Value::Object(Object::new())),
                ]
                .into_iter()
                .collect(),
            })
            .collect())
    }
}

impl PortDeps for Deps {
    fn settle_goal_tree(&self, _scope: &str, _status: TerminalStatus) -> Result<(), AppError> {
        Ok(())
    }
    fn build_task_aware_provider(
        &self,
        _name: &str,
        _task: &TaskClassification,
        _phase: AgentPhase,
        _options: TaskAwareOptions,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(None)
    }
    fn maybe_compact_session(
        &self,
        _session: &SessionRef,
        _name: &str,
        _model: Option<&str>,
        _system: &JsString,
        _chars: f64,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn save_budget_exceeded_checkpoint(
        &self,
        _p: BudgetCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn save_rolling_checkpoint(
        &self,
        _p: EpochCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn clear_run_checkpoint(
        &self,
        _task_id: String,
    ) -> Option<LocalFuture<'static, Result<(), AppError>>> {
        None
    }
    fn with_task_execution_context(
        &self,
        context: TaskExecutionContext,
        run: LocalFuture<'static, Result<AgentRunResult, AppError>>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>> {
        *self.scope.borrow_mut() = Some(context);
        Box::pin(async move { sb_rt::start(run).await })
    }
    fn port_on_epoch_rollover(
        &self,
        _continued: bool,
        _epoch: f64,
        _state: &AgentState,
        _ctx: &EngineRunContext,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn record_in_run_trajectory_credit(&self, _c: TrajectoryCredit) -> Result<(), AppError> {
        Ok(())
    }
    fn map_terminal_reason_to_message_key(
        &self,
        _reason: Option<&str>,
        _status: TerminalStatus,
    ) -> Option<MessageKey> {
        None
    }
    fn create_gateway(&self) -> Rc<ModelGateway> {
        Rc::clone(self.gateway.borrow().as_ref().unwrap())
    }
    fn random_uuid(&self) -> String {
        self.uuids.set(self.uuids.get() + 1);
        format!("uuid-{}", self.uuids.get())
    }
    fn phase_refuses(&self, _name: &str, _phase: AgentPhase) -> bool {
        false
    }
}

// ─── The run ─────────────────────────────────────────────────────────────────

pub fn assignment(provider_name: &str) -> SupervisorAssignment {
    SupervisorAssignment {
        role: sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorRole::Executor,
        provider_name: provider_name.to_owned(),
        model_id: Some("m".to_owned()),
        provider: provider(provider_name),
        reason: String::new(),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
        served_by: None,
        substitution: None,
    }
}

/// A strategy whose reviewer is `reviewer`.
pub fn strategy(reviewer: &str) -> SupervisorExecutionStrategy {
    SupervisorExecutionStrategy {
        task: sb_kernel::agent_core::routing::task_classifier::TaskClassifier.classify("x"),
        planner: assignment("p"),
        executor: assignment("p"),
        reviewer: assignment(reviewer),
        synthesizer: assignment("p"),
        uses_multiple_providers: false,
        provider_pinned: false,
    }
}

pub fn session_of(messages: Vec<Message>) -> SessionRef {
    Rc::new(RefCell::new(Session {
        messages,
        ..Session::default()
    }))
}

pub fn user_session(text: &str) -> SessionRef {
    session_of(vec![message("user", value(text))])
}

/// A run context over the autonomy bundle the run of `prompt` would build.
pub fn run_context(prompt: &str, session: SessionRef) -> EngineRunContext {
    start_logger();
    let bundle = create_autonomy_bundle(CreateAutonomyBundleParams {
        error_learning: None,
        prompt: prompt.into(),
        iteration_budget: 20.0,
        strada_deps: None,
        project_path: None,
        design_doc: None,
        project_world_summary: None,
        project_world_fingerprint: None,
        include_control_loop_tracker: false,
        previous_journal_snapshot: None,
        conformance_enabled: None,
        conformance_framework_paths_only: None,
        loop_fingerprint_threshold: None,
        loop_fingerprint_window: None,
        loop_density_threshold: None,
        loop_density_window: None,
        loop_max_recovery_episodes: None,
        loop_stale_analysis_threshold: None,
        loop_hard_cap_replan: None,
        loop_hard_cap_block: None,
        tool_metadata: None,
    })
    .unwrap();
    let mut ctx = common_eng2::run_context();
    ctx.session = session;
    ctx.identity_key = "id-1".to_owned();
    ctx.progress_title = "Task".into();
    ctx.error_recovery = Rc::new(bundle.error_recovery);
    ctx.task_planner = Rc::new(RefCell::new(bundle.task_planner));
    ctx.self_verification = Rc::new(RefCell::new(bundle.self_verification));
    ctx.execution_journal = Rc::new(RefCell::new(bundle.execution_journal));
    ctx.strada_conformance = Rc::new(bundle.strada_conformance);
    ctx.control_loop_tracker = bundle
        .control_loop_tracker
        .map(|t| Rc::new(RefCell::new(t)));
    ctx.last_assignment = RefCell::new(Some(assignment("p")));
    ctx
}

struct Clockless;
impl RunClockView for Clockless {
    fn now(&self) -> f64 {
        0.0
    }
    fn remaining_task_ms(&self) -> f64 {
        f64::INFINITY
    }
}

pub fn run_scope(controller: &AbortController) -> Rc<dyn ParentRun> {
    Rc::new(ParentRunScope {
        signal: controller.signal().clone(),
        budget: create_budget(1000.0, 1.0, None),
        clock_view: Rc::new(Clockless),
        metric_id: None,
        instinct_user_id: None,
    })
}

/// `createInitialState(task)`, transitioned to `phase` where that is not the initial one.
pub fn state(task: &str, phase: AgentPhase) -> AgentState {
    let initial = create_initial_state(task.into());
    if phase == initial.phase {
        return initial;
    }
    transition_phase(&initial, phase).unwrap()
}

/// The arguments of one tool turn over the run's session.
pub struct Turn {
    pub split: PhaseCallSplit,
    pub state: AgentState,
    pub response_text: &'static str,
    pub run_scope: Rc<dyn ParentRun>,
}

impl Turn {
    pub fn new(calls: &[ToolCall], state: AgentState, response_text: &'static str) -> Self {
        Turn {
            split: all_calls_run(calls),
            state,
            response_text,
            run_scope: run_scope(&AbortController::new()),
        }
    }

    pub async fn run(self, deps: &Rc<Deps>, ctx: &Rc<EngineRunContext>) -> ToolTurnResult {
        execute::port_execute_tool_turn(
            deps.clone(),
            ExecuteToolCallsParams {
                calls: self.split.runnable.clone(),
                session: ctx.session.clone(),
                state: self.state,
                response_text: self.response_text.into(),
                run_scope: self.run_scope,
                split: self.split,
            },
            ctx.clone(),
        )
        .await
        .unwrap()
    }
}
