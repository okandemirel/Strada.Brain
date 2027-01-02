//! The port cases' shell: every trait the engine port asks for, over recording stand-ins.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_config::config::config_types::ConsensusMode;
use sb_config::config::config_types::types::tasks::{
    EscalationPolicy, InteractionConfig, InteractionMode, TaskConfig,
};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionTrace, PhaseOutcome, TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState};
use sb_contracts::agents::providers::provider_core_interface::{
    ToolCall, ToolDefinition, ToolResult,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::tasks::types::{TaskProgressKind, TaskProgressSignal};
use sb_contracts::traits::{MonitorSink, TaskControl};
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::accounting::{AccountingDeps, MetricsRecording, PhaseRecorder};
use sb_engine::agent_core::engine::budget::BudgetDeps;
use sb_engine::agent_core::engine::engine_deps::{
    EngineRunContext, RoutingContextSource, ToolExecutionMode,
};
use sb_engine::agent_core::engine::port::{
    PortDeps, TaskExecutionContext, TrajectoryCredit, create_agent_core_port,
};
use sb_engine::agent_core::engine::prepare_iteration::PrepareIterationDeps;
use sb_engine::agent_core::engine::reflection::{
    ProactiveDecomposition, ReactiveDecomposition, ReflectionDeps, TaskContextView,
};
use sb_engine::agent_core::engine::render::{ProfileStore, RenderDeps};
use sb_engine::agent_core::engine::review::{EngineClassifier, ReviewDeps};
use sb_engine::agent_core::engine::setup::{SessionInstinctIds, SetupDeps, SetupProfileStore};
use sb_engine::agent_core::engine::synthesis::{EngineProviderManager, SynthesisDeps};
use sb_engine::agent_core::engine::tool_turn::{PlainLoopStep, ToolTurnDeps};
use sb_engine::agent_core::runner::agent_runner::AgentRunResult;
use sb_engine::agent_core::runner::orchestrator_port::*;
use sb_engine::agent_core::runner::runner_factory::AgentCorePort;
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::model::model_gateway::{ModelGateway, SilentStreamPort};
use sb_kernel::agent_core::runner::agent_runner::RunnerMode;
use sb_learning::agents::instinct_retriever::InstinctRetriever;
use sb_prompt::agents::orchestrator_context_builder::collaborators::ContextBuilderDeps;
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, PickedProviders};
use sb_session::agents::orchestrator_session_manager::{SessionManager, SessionRef};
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
    RoutingProviders, SupervisorExecutionStrategy, SupervisorRoutingContext, TaskClassifying,
};
use sb_turn::agents::orchestrator_write_gate::ChatWork;
use sb_values::agents::resilience_messages::MessageKey;

use crate::common_eng2::{Channel, provider, session_manager};

/// `provider`, `model`, and the status of a phase outcome.
pub type Row = Vec<String>;

#[derive(Default)]
pub struct Recorder {
    pub traces: RefCell<Vec<Row>>,
    pub outcomes: RefCell<Vec<Row>>,
}

fn row(parts: [&str; 3]) -> Row {
    parts
        .into_iter()
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect()
}

impl PhaseRecorder for Recorder {
    fn record_execution_trace(&self, r: ExecutionTrace) -> Result<(), AppError> {
        self.traces.borrow_mut().push(row([
            &r.provider,
            r.model.as_deref().unwrap_or_default(),
            "",
        ]));
        Ok(())
    }
    fn record_phase_outcome(&self, r: PhaseOutcome) -> Result<(), AppError> {
        self.outcomes.borrow_mut().push(row([
            &r.provider,
            r.model.as_deref().unwrap_or_default(),
            r.status.as_str(),
        ]));
        Ok(())
    }
}

/// `recordMetricEnd`, as the metrics recorder receives it.
#[derive(Default)]
pub struct Metrics {
    pub ended: RefCell<Vec<AgentPhase>>,
}

impl MetricsRecording for Metrics {
    fn start_task(
        &self,
        _t: sb_records::metrics::metrics_recorder::TaskStart,
    ) -> Result<String, AppError> {
        Ok("metric-1".to_owned())
    }
    fn end_task(
        &self,
        _id: &str,
        r: sb_records::metrics::metrics_recorder::TaskEnd,
    ) -> Result<(), AppError> {
        self.ended.borrow_mut().push(r.agent_phase);
        Ok(())
    }
}

/// The provider manager: one provider, filed under `seat`.
#[derive(Clone)]
pub struct Providers {
    pub provider: Rc<dyn IAIProvider>,
    pub seat: String,
    pub model: String,
}

impl PickedProviders for Providers {
    fn get_active_info(&self, _key: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some(self.seat.clone()),
            model: Some(self.model.clone()),
            selection_mode: None,
        }))
    }
}
impl RoutingProviders for Providers {
    fn get_provider(&self, _key: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(Rc::clone(&self.provider))
    }
}
impl EngineProviderManager for Providers {}

struct Fixed;
fn simple_analysis() -> TaskClassification {
    TaskClassification {
        r#type: TaskType::Analysis,
        complexity: TaskComplexity::Simple,
        criticality: TaskCriticality::Low,
    }
}
impl TaskClassifying for Fixed {
    fn classify(&self, _prompt: &str) -> TaskClassification {
        simple_analysis()
    }
}
impl EngineClassifier for Fixed {
    fn classify(&self, _prompt: &str) -> TaskClassification {
        simple_analysis()
    }
    fn classify_tool_call(&self, _tool: &str) -> TaskClassification {
        simple_analysis()
    }
}

type OnRollover = Box<dyn Fn(&EngineRunContext)>;
type Compact = Box<dyn Fn(&SessionRef)>;

pub struct World {
    pub channel: Rc<Channel>,
    pub manager: Rc<SessionManager>,
    pub providers: RefCell<Providers>,
    pub recorder: Rc<Recorder>,
    pub metrics: Rc<Metrics>,
    pub credits: RefCell<Vec<bool>>,
    pub cleared: RefCell<Vec<Option<bool>>>,
    /// Stands in for `maybeCompactSession`.
    pub compact: RefCell<Option<Compact>>,
    /// The `userMessage` of each proactive decomposition.
    pub proactive: RefCell<Vec<JsString>>,
    /// Run by `on_epoch_rollover`, the one call that hands the run context to the shell.
    pub on_rollover: RefCell<Option<OnRollover>>,
    pub streaming: Cell<Option<bool>>,
    instincts: SessionInstinctIds,
}

impl World {
    pub fn new() -> Rc<Self> {
        let channel = Rc::new(Channel::default());
        Rc::new(Self {
            manager: session_manager(Rc::clone(&channel)),
            channel,
            providers: RefCell::new(Providers {
                provider: provider("scripted"),
                seat: "scripted".to_owned(),
                model: "m-1".to_owned(),
            }),
            recorder: Rc::default(),
            metrics: Rc::default(),
            credits: RefCell::default(),
            cleared: RefCell::default(),
            compact: RefCell::default(),
            proactive: RefCell::default(),
            on_rollover: RefCell::default(),
            streaming: Cell::new(None),
            instincts: Rc::new(RefCell::new(LinkedHashMap::new())),
        })
    }

    /// `createAgentCorePort` over this world.
    pub fn port(self: &Rc<Self>) -> AgentCorePort {
        create_agent_core_port(Rc::clone(self) as Rc<dyn PortDeps>).unwrap()
    }

    /// Runs `body` over the port's run context.
    pub fn with_run_context(
        &self,
        port: &AgentCorePort,
        body: impl Fn(&EngineRunContext) + 'static,
    ) {
        *self.on_rollover.borrow_mut() = Some(Box::new(body));
        let state = sb_contracts::agents::agent_state::create_initial_state("x".into());
        drop(port.port.on_epoch_rollover(false, 1.0, state).unwrap());
    }
}

/// `setupRun` of an interactive run on `chat-1`.
pub async fn setup(port: &AgentCorePort) -> RunSetup {
    port.port
        .setup_run(AgentRunSetupInput {
            prompt: "plan it".into(),
            chat_id: "chat-1".to_owned(),
            channel_type: "web".to_owned(),
            user_id: None,
            instinct_owner: None,
            conversation_id: None,
            attachments: None,
            user_content: None,
            mode: RunnerMode::Interactive,
            assigned_provider: None,
            assigned_model: None,
            task_run_id: None,
            parent_metric_id: None,
            on_usage: None,
            workspace_lease: None,
            workspace_lease_retained: None,
            workspace_policy: None,
            goal_context: None,
            monitor_scope: None,
        })
        .await
        .unwrap()
}

impl RoutingContextSource for World {
    fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext {
        SupervisorRoutingContext {
            provider_manager: Rc::new(self.providers.borrow().clone()),
            provider_router: None,
            model_intelligence: None,
            metrics: None,
            rate_limiter: None,
            task_classifier: Rc::new(Fixed),
            health: self.provider_health(),
        }
    }
}

impl AccountingDeps for World {
    fn resolve_task_run_id(&self, _chat: Option<&str>, explicit: Option<&str>) -> Option<String> {
        Some(explicit.unwrap_or("run-1").to_owned())
    }
    fn provider_router(&self) -> Option<Rc<dyn PhaseRecorder>> {
        Some(self.recorder.clone())
    }
    fn metrics_recorder(&self) -> Option<Rc<dyn MetricsRecording>> {
        Some(self.metrics.clone())
    }
    fn metrics(&self) -> Option<Rc<dyn UsageMetrics>> {
        None
    }
    fn rate_limiter(&self) -> Option<Rc<dyn UsageRateLimiter>> {
        None
    }
}

impl SynthesisDeps for World {
    fn provider_manager(&self) -> Rc<dyn EngineProviderManager> {
        Rc::new(self.providers.borrow().clone())
    }
}

impl ReviewDeps for World {
    fn system_prompt(&self) -> JsString {
        "SYSTEM".into()
    }
    fn task_classifier(&self) -> Rc<dyn EngineClassifier> {
        Rc::new(Fixed)
    }
    fn streaming_enabled(&self) -> Option<bool> {
        self.streaming.get()
    }
}

impl RenderDeps for World {
    fn budget_deps(&self) -> BudgetDeps {
        BudgetDeps {
            unified_budget_manager: Rc::new(|| None),
            task_config: TaskConfig {
                concurrency_limit: 1.0,
                message_burst_window_ms: 0.0,
                message_burst_max_messages: 1.0,
                interactive_max_iterations: 10.0,
                interactive_token_budget: 1000.0,
                background_epoch_max_iterations: 10.0,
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
        Rc::clone(&self.manager)
    }
    fn user_profile_store(&self) -> Option<Rc<dyn ProfileStore>> {
        None
    }
    fn default_language(&self) -> String {
        "en".to_owned()
    }
}

impl ReflectionDeps for World {
    fn progress_assessment_enabled(&self) -> bool {
        false
    }
    fn task_manager(&self) -> Option<Rc<dyn TaskControl>> {
        None
    }
    fn get_task_execution_context(&self) -> Option<TaskContextView> {
        None
    }
    fn require_plan_review(
        &self,
        _chat_id: &str,
        _reason: &str,
        _plan_text: &JsString,
        _requested_by: &str,
    ) -> Result<(), AppError> {
        unreachable!("no plan is reviewed")
    }
    fn build_intervention_deps(
        &self,
        _system_prompt: Rc<dyn Fn() -> JsString>,
    ) -> Result<Rc<dyn InterventionDeps>, AppError> {
        unreachable!("no handler runs")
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
            tool_metadata_by_name: Rc::default(),
        })
    }
    fn synthesize_user_facing_response(
        &self,
        _params: SynthesisParams,
    ) -> LocalFuture<'static, Result<JsString, AppError>> {
        unreachable!("no handler runs")
    }
    fn run_proactive_goal_decomposition(
        &self,
        o: ProactiveDecomposition,
    ) -> LocalFuture<'static, Result<AgentState, AppError>> {
        self.proactive.borrow_mut().push(o.user_message);
        Box::pin(std::future::ready(Ok(o.agent_state)))
    }
    fn run_reactive_goal_decomposition(
        &self,
        _o: ReactiveDecomposition,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn chat_work(&self) -> ChatWork {
        Rc::new(|| Err(AppError::new("no chat work")))
    }
}

impl SetupDeps for World {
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
        Rc::clone(&self.instincts)
    }
    fn monitor_lifecycle(&self) -> Option<Rc<dyn MonitorSink>> {
        None
    }
    fn strada_deps(&self) -> Option<StradaDepsStatus> {
        None
    }
    fn project_path(&self) -> Option<String> {
        None
    }
    fn get_context_builder_context(&self) -> Rc<ContextBuilderDeps> {
        Rc::new(ContextBuilderDeps {
            memory_manager: None,
            rag_pipeline: None,
            task_execution_store: None,
            soul_loader: None,
            dm_policy: None,
            active_goal_trees: Rc::default(),
            project_path: "/projects/port".to_owned(),
            default_language: "en".to_owned(),
            system_prompt: "base".into(),
            task_classifier: Box::new(|_| Ok(simple_analysis())),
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
        _query_text: &JsString,
        _supports_vision: bool,
    ) -> Result<SessionRef, AppError> {
        unreachable!("the runs here are interactive")
    }
    fn build_fixed_supervisor_execution_strategy(
        &self,
        _prompt: &JsString,
        _identity_key: &str,
        _provider_name: &str,
        _model_id: Option<&str>,
        _provider: Rc<dyn IAIProvider>,
    ) -> Result<SupervisorExecutionStrategy, AppError> {
        unreachable!("no run is pinned")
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
    fn settle_run_response(&self, _chat: &str, _mode: ToolExecutionMode) -> Result<(), AppError> {
        Ok(())
    }
    fn clear_run_instinct_credits(
        &self,
        _chat_id: &str,
        success: Option<bool>,
        _task_run_id: Option<&str>,
    ) -> Result<(), AppError> {
        self.cleared.borrow_mut().push(success);
        Ok(())
    }
}

impl PrepareIterationDeps for World {
    fn build_worker_tool_definitions(
        &self,
        _task: &TaskClassification,
    ) -> Result<Vec<ToolDefinition>, AppError> {
        Ok(Vec::new())
    }
}

impl ToolTurnDeps for World {
    fn consensus_manager(&self) -> Option<Rc<dyn Consulting>> {
        None
    }
    fn consensus_mode(&self) -> ConsensusMode {
        ConsensusMode::Always
    }
    fn confidence_estimator(&self) -> Option<Rc<dyn Estimating>> {
        None
    }
    fn execute_tool_calls(
        &self,
        _chat_id: String,
        _calls: Vec<ToolCall>,
        _options: ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>> {
        unreachable!("no tool runs")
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
        _calls: &[ToolCall],
        _language: ProgressLanguage,
    ) -> Result<TaskProgressSignal, AppError> {
        Ok(TaskProgressSignal {
            kind: TaskProgressKind::Analysis,
            message: JsString::new(),
            user_summary: None,
            reason: None,
            files: None,
            tool_names: None,
            delegation_type: None,
        })
    }
    fn emit_plain_loop_step(&self, _step: PlainLoopStep) -> Result<(), AppError> {
        Ok(())
    }
}

impl PortDeps for World {
    fn settle_goal_tree(&self, _scope: &str, _status: TerminalStatus) -> Result<(), AppError> {
        Ok(())
    }
    fn build_task_aware_provider(
        &self,
        _name: &str,
        _task: &TaskClassification,
        _phase: AgentPhase,
        _options: sb_providers::agents::providers::selection::task_aware_provider::TaskAwareOptions,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(None)
    }
    fn maybe_compact_session(
        &self,
        session: &SessionRef,
        _name: &str,
        _model: Option<&str>,
        _system: &JsString,
        _chars: f64,
    ) -> Result<(), AppError> {
        if let Some(compact) = self.compact.borrow().as_ref() {
            compact(session);
        }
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
    fn with_task_execution_context(
        &self,
        _context: TaskExecutionContext,
        run: LocalFuture<'static, Result<AgentRunResult, AppError>>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>> {
        run
    }
    fn port_on_epoch_rollover(
        &self,
        _continued: bool,
        _epoch: f64,
        _state: &AgentState,
        ctx: &EngineRunContext,
    ) -> Result<(), AppError> {
        if let Some(body) = self.on_rollover.borrow().as_ref() {
            body(ctx);
        }
        Ok(())
    }
    fn record_in_run_trajectory_credit(&self, c: TrajectoryCredit) -> Result<(), AppError> {
        self.credits.borrow_mut().push(c.success);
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
        let stream: SilentStreamPort = Rc::new(|_| unreachable!("no model turn"));
        Rc::new(ModelGateway::new(stream))
    }
    fn random_uuid(&self) -> String {
        "uuid-1".to_owned()
    }
    fn phase_refuses(&self, _name: &str, _phase: AgentPhase) -> bool {
        false
    }
}

/// What the channel was sent, as text.
pub fn sent_texts(channel: &Channel) -> Vec<String> {
    channel
        .sent
        .borrow()
        .iter()
        .map(|entry| match entry {
            Value::Array(parts) => parts[2].as_str().unwrap().to_string_lossy(),
            _ => unreachable!(),
        })
        .collect()
}

/// An object of string members.
pub fn input(members: &[(&str, &str)]) -> Object {
    members.iter().map(|(k, v)| (*k, Value::from(*v))).collect()
}
