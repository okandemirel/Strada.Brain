//! The cases of `agent-core/runner/v2-agent-runner{.integration,.text-consensus}.test.ts` and of
//! `agents/orchestrator-loop-shared.test.ts` that need the real engine port: the real runner,
//! control plane, model gateway and port, over a scripted model stream.
//!
//! What the original asserts about orchestrator code is stood in by [`Deps`], behind the
//! traits the engine is handed: `execute_tool_calls` (the tools and their capability guard),
//! `emit_tool_result` (instinct attribution), `build_fresh_run_session`,
//! `with_task_execution_context`, `run_proactive_goal_decomposition` (the plan call and its
//! billing), `map_terminal_reason_to_message_key` and `phase_refuses`.

#![allow(clippy::unwrap_used, clippy::too_many_lines)]

#[path = "../../sb-turn/tests/common_w7t2/mod.rs"]
mod common_w7t2;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use common_w7t2::{Trace, World, start_logger};
use hashlink::LinkedHashMap;
use sb_config::config::config_types::ConsensusMode;
use sb_config::config::config_types::defaults::DEFAULT_TASK_CONFIG;
use sb_config::config::config_types::types::tasks::{
    EscalationPolicy, InteractionConfig, InteractionMode, TaskConfig,
};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agent_core::routing::routing_types::{
    ConsensusResult, ConsensusStrategy, ExecutionTrace, PhaseOutcome, TaskClassification,
};
use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, create_initial_state};
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, TokenUsage, ToolCall,
    ToolDefinition, ToolResult,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::supervisor::supervisor_types::WorkerUsageEvent;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::tasks::types::{
    GoalContext, TaskProgressKind, TaskProgressSignal, TaskWorkspacePolicy,
};
use sb_contracts::traits::{MonitorSink, TaskControl};
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::accounting::{
    AccountingDeps, MetricsRecording, PhaseRecorder, record_provider_usage,
};
use sb_engine::agent_core::engine::budget::BudgetDeps;
use sb_engine::agent_core::engine::decompose::decompose_goals_if_planning;
use sb_engine::agent_core::engine::dispatch::context::{
    build_interactive_end_turn_context, build_reflection_core_context,
};
use sb_engine::agent_core::engine::engine_deps::{
    EngineRunContext, RoutingContextSource, ToolExecutionMode,
};
use sb_engine::agent_core::engine::port::{
    PortDeps, TaskExecutionContext, TrajectoryCredit, create_agent_core_port,
};
use sb_engine::agent_core::engine::prepare_iteration::{
    PrepareIterationDeps, PrepareIterationParams, prepare_iteration,
};
use sb_engine::agent_core::engine::reflection::{
    AutonomyCheck, ProactiveDecomposition, ReactiveDecomposition, ReflectionDeps, TaskContextView,
};
use sb_engine::agent_core::engine::render::{ProfileStore, RenderDeps};
use sb_engine::agent_core::engine::review::{EngineClassifier, ReviewDeps};
use sb_engine::agent_core::engine::setup::{
    SessionInstinctIds, SetupDeps, SetupProfileStore, setup_agent_core_run,
};
use sb_engine::agent_core::engine::synthesis::{EngineProviderManager, SynthesisDeps};
use sb_engine::agent_core::engine::tool_turn::{PlainLoopStep, ToolTurnDeps};
use sb_engine::agent_core::runner::agent_runner::{AgentRunResult, AgentRunner};
use sb_engine::agent_core::runner::orchestrator_port::*;
use sb_engine::agent_core::runner::runner_factory::AgentCorePort;
use sb_engine::agent_core::runner::v2_agent_runner::{V2AgentRunner, V2RunnerDeps};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_kernel::agent_core::control::capability_bindings::{
    CapabilitySeedSignals, seed_capabilities,
};
use sb_kernel::agent_core::control::capability_guard::{
    CapabilityAdapter, GuardExecuteParams, GuardExecuteResult, guard_execute,
};
use sb_kernel::agent_core::control::capability_registry::{
    CapabilityRegistry, DEFAULT_CAPABILITY_CONFIG, format_blocked,
};
use sb_kernel::agent_core::control::control_plane::{ControlPlaneDeps, create_control_plane};
use sb_kernel::agent_core::control::iteration_health_core_adapter::IterationHealthCoreAdapter;
use sb_kernel::agent_core::engine::instinct_scope::instinct_scope_key;
use sb_kernel::agent_core::engine::phase_write_access::{phase_allows_writes, phase_write_refusal};
use sb_kernel::agent_core::model::model_gateway::{ModelGateway, SilentStreamPort};
use sb_kernel::agent_core::routing::confidence_estimator::ConfidenceEstimator;
use sb_kernel::agent_core::routing::consensus_manager::{
    ConsensusConfig, ConsensusManager, DEFAULT_CONSENSUS_CONFIG, VerifyParams,
};
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_kernel::agent_core::runner::agent_runner::{AgentRunRequest, IOStrategy, RunnerMode};
use sb_kernel::agents::iteration_health_tracker::IterationHealthTracker;
use sb_learning::agents::instinct_retriever::{InstinctRetriever, InstinctRetrieverOptions};
use sb_learning::learning::matching::pattern_matcher::{PatternMatcher, PatternMatcherOptions};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_log::get_log_ring_buffer;
use sb_memory::memory::unified::user_profile_store::{ProfileUpdates, UserProfileStore};
use sb_prompt::agents::orchestrator_context_builder::collaborators::ContextBuilderDeps;
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::selection::model_selector::{
    ActiveInfo, AvailableProvider, PickedProviders,
};
use sb_providers::agents::providers::selection::task_aware_provider::TaskAwareOptions;
use sb_replay::TempDir;
use sb_rt::agent_core::control::clock::{Clock, FakeClock};
use sb_rt::{AbortController, AbortSignal, Task, Thrown};
use sb_session::agents::message::{Message, message};
use sb_session::agents::orchestrator_session_manager::{
    InteractionPolicy, Session, SessionManager, SessionManagerDeps, SessionRef,
};
use sb_sqlite::Db;
use sb_turn::agents::orchestrator_clarification::ClarificationContext;
use sb_turn::agents::orchestrator_consensus::Consulting;
use sb_turn::agents::orchestrator_end_turn_handler::InteractiveEndTurnContext;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    InterventionDeps, SynthesisParams, ToolExecutionOptions,
};
use sb_turn::agents::orchestrator_loop_shared::Estimating;
use sb_turn::agents::orchestrator_reflection_handler::{HandlerCore, InteractiveHandlerContext};
use sb_turn::agents::orchestrator_supervisor_routing::accounting::{
    UsageMetrics, UsageRateLimiter,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    RoutingProviders, SupervisorExecutionStrategy, SupervisorRoutingContext,
};
use sb_turn::agents::orchestrator_write_gate::ChatWork;
use sb_values::agents::autonomy::terminal_outcome::{RunStatus, terminal_message_key_of};
use sb_values::agents::resilience_messages::MessageKey;
use sb_values::common::cost_model::CacheableTokenUsage;
use sb_verify::agents::autonomy::interaction_policy::InteractionGateState;
use sb_verify::agents::autonomy::self_verification::{
    SelfVerification, get_latest_global_build_state,
};
use sb_verify::agents::autonomy::verifier_pipeline::reset_no_work_evidence_gates;
use sb_verify::agents::autonomy::verifier_pipeline_unverifiable::reset_unverifiable_state;

const PROJECT: &str = "/projects/test-project";

/// One case at a time: the log ring buffer and the run-wide notices are the process's.
fn go<F: Future + 'static>(case: F) {
    static SERIAL: Mutex<()> = Mutex::new(());
    let _held = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    start_logger();
    reset_unverifiable_state();
    reset_no_work_evidence_gates();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        case.await;
    })
    .unwrap();
}

// ─── The scripted model ──────────────────────────────────────────────────────

/// What one model call was made with.
struct ModelCall {
    tools: Vec<String>,
    messages: String,
}

fn reply(text: &str) -> ProviderResponse {
    ProviderResponse {
        text: text.into(),
        tool_calls: Vec::new(),
        stop_reason: StopReason::EndTurn,
        usage: Some(TokenUsage {
            input_tokens: 5.0,
            output_tokens: 5.0,
            total_tokens: 10.0,
            ..TokenUsage::default()
        }),
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

fn object(fields: &[(&str, &str)]) -> Value {
    let mut out = Object::new();
    for (key, value) in fields {
        out.insert(*key, Value::from(*value));
    }
    Value::Object(out)
}

fn call(id: &str, name: &str, fields: &[(&str, &str)]) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: name.into(),
        input: object(fields),
        provider_metadata: None,
    }
}

fn uses(text: &str, calls: Vec<ToolCall>) -> ProviderResponse {
    ProviderResponse {
        tool_calls: calls,
        stop_reason: StopReason::ToolUse,
        ..reply(text)
    }
}

/// The answer to the k-th call (from 0).
type Script = Box<dyn Fn(usize, &ModelCall) -> Result<ProviderResponse, AppError>>;

/// The calls in turn; the last answer repeats.
fn in_turn(replies: Vec<Result<ProviderResponse, AppError>>) -> Script {
    Box::new(move |k, _| replies[k.min(replies.len() - 1)].clone())
}

fn plan_call_done(tool_call: ToolCall) -> Script {
    in_turn(vec![
        Ok(reply("plan")),
        Ok(uses("", vec![tool_call])),
        Ok(reply("done")),
    ])
}

// ─── What the deps are built from ────────────────────────────────────────────

/// The capability guard of the original's tool turn, around the bridge tool.
struct Bridge {
    registry: CapabilityRegistry,
    revives: Option<Revives>,
}

struct Revives;
impl CapabilityAdapter for Revives {
    fn capability_id(&self) -> &str {
        "mcp:strada"
    }
    fn revive(&self) -> Task<Result<bool, AppError>> {
        sb_rt::start(async { Ok(true) })
    }
}

#[derive(Default)]
struct Opts {
    script: Option<Script>,
    task_config: Option<TaskConfig>,
    profiles: Option<Rc<UserProfileStore>>,
    retriever: Option<InstinctRetriever>,
    /// What every call an intervention makes is answered with.
    reviewer_says: Option<&'static str>,
    no_tools: bool,
    consensus: Option<Rc<Seat>>,
    bridge: Option<Rc<Bridge>>,
    /// Tool names whose result is an error.
    failing: Vec<&'static str>,
    /// The tool batch throws this.
    tools_throw: Option<&'static str>,
    /// The plan call, billed under `planner`.
    bills_plan: bool,
    /// The first model reply of each run waits for this many runs' instinct sets.
    gate: usize,
}

/// The options one tool batch ran with.
struct Ran {
    calls: Vec<ToolCall>,
    options: ToolExecutionOptions,
}

#[derive(Default)]
struct Seen {
    model: RefCell<Vec<Rc<ModelCall>>>,
    batches: RefCell<Vec<Rc<Ran>>>,
    /// The tools that actually ran.
    executed: RefCell<Vec<String>>,
    provider_keys: RefCell<Vec<String>>,
    fresh_sessions: Cell<usize>,
    proactive: Cell<usize>,
    settled: RefCell<Vec<String>>,
    session: RefCell<Option<SessionRef>>,
    /// Tool name, path input, the run's instinct set at `tool:result`.
    attributed: RefCell<Vec<(String, String, Vec<String>)>>,
    /// The instinct store's keys at each tool batch.
    keys_mid_run: RefCell<Vec<Vec<String>>>,
    instincts_mid_run: RefCell<Vec<Vec<Vec<String>>>>,
    build_mid_run: RefCell<Vec<Option<bool>>>,
    rate: RefCell<Vec<(f64, f64, String)>>,
    metric_usage: RefCell<Vec<(f64, f64, String)>>,
    second_chats: Cell<usize>,
}

struct Scope(TaskExecutionContext);

struct Deps {
    seen: Rc<Seen>,
    opts: Opts,
    world: Rc<World>,
    provider: Rc<dyn IAIProvider>,
    manager: Rc<SessionManager>,
    instincts: SessionInstinctIds,
    chat_work: ChatWork,
}

fn deps(mut opts: Opts) -> Rc<Deps> {
    let seen = Rc::new(Seen::default());
    let mut spec = Object::new();
    if let Some(text) = opts.reviewer_says {
        spec.insert("replies", Value::Array(vec![Value::from(text); 32]));
    }
    let world = World::new(
        Value::Object(spec),
        Trace::new("<no-project>".to_owned(), "<kiln>".to_owned(), false),
    );
    let provider: Rc<dyn IAIProvider> = Rc::new(Named("mock", Rc::clone(&seen)));
    if opts.script.is_none() {
        opts.script = Some(in_turn(vec![Ok(reply("done"))]));
    }
    let manager = SessionManager::new(SessionManagerDeps {
        channel: Rc::new(Channel),
        interaction_policy: Rc::new(Gate),
        active_goal_trees: Rc::default(),
        pending_resume_trees: Rc::default(),
        memory_manager: None,
        session_summarizer: None,
        re_retrieval_config: None,
        embedding_provider: None,
        rag_pipeline: None,
        instinct_retriever: None,
        event_emitter: None,
        task_execution_store: None,
        sessions_dir: None,
    })
    .unwrap();
    Rc::new(Deps {
        seen,
        opts,
        world,
        provider,
        manager,
        instincts: Rc::new(RefCell::new(LinkedHashMap::new())),
        chat_work: Rc::new(|| Err(AppError::new("no chat work"))),
    })
}

/// A provider that only counts what is asked of it directly: the model stream is scripted.
struct Named(&'static str, Rc<Seen>);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Named {
    fn name(&self) -> String {
        self.0.to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        if self.0 == "second" {
            self.1.second_chats.set(self.1.second_chats.get() + 1);
        }
        Ok(reply("APPROVE"))
    }
}

struct Channel;

#[async_trait::async_trait(?Send)]
impl IChannelSender for Channel {
    async fn send_text(&self, _chat: &str, _body: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    async fn send_markdown(
        &self,
        _chat: &str,
        _body: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

struct Gate;
impl InteractionPolicy for Gate {
    fn get(&self, _chat: &str) -> Option<InteractionGateState> {
        None
    }
}

struct Router;
impl PhaseRecorder for Router {
    fn record_execution_trace(&self, _r: ExecutionTrace) -> Result<(), AppError> {
        Ok(())
    }
    fn record_phase_outcome(&self, _r: PhaseOutcome) -> Result<(), AppError> {
        Ok(())
    }
}

struct Providers(Rc<dyn IAIProvider>, Rc<Seen>);
impl PickedProviders for Providers {
    fn get_active_info(&self, _key: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some("mock".to_owned()),
            model: Some("mock-model".to_owned()),
            selection_mode: None,
        }))
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(["mock", "second"]
            .into_iter()
            .map(|name| AvailableProvider {
                name: name.to_owned(),
                default_model: None,
            })
            .collect())
    }
}
impl RoutingProviders for Providers {
    fn get_provider(&self, key: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        self.1.provider_keys.borrow_mut().push(key.to_owned());
        Ok(Rc::clone(&self.0))
    }
    fn get_provider_by_name(
        &self,
        name: &str,
        _model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok((name == "second")
            .then(|| Rc::new(Named("second", Rc::clone(&self.1))) as Rc<dyn IAIProvider>))
    }
    fn get_primary_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        self.get_provider_by_name(name, model)
    }
}
impl EngineProviderManager for Providers {}

struct Usage(Rc<Seen>);
impl UsageMetrics for Usage {
    fn record_token_usage(&self, input: f64, output: f64, provider: &str) {
        self.0
            .metric_usage
            .borrow_mut()
            .push((input, output, provider.to_owned()));
    }
}
impl UsageRateLimiter for Usage {
    fn record_token_usage(
        &self,
        usage: CacheableTokenUsage,
        provider: &str,
    ) -> Result<(), AppError> {
        assert_eq!(usage.cache_creation_input_tokens, None);
        assert_eq!(usage.cache_read_input_tokens, None);
        self.0.rate.borrow_mut().push((
            usage.input_tokens,
            usage.output_tokens,
            provider.to_owned(),
        ));
        Ok(())
    }
}

/// The second seat's gate, the real manager, counted.
struct Seat {
    inner: Rc<ConsensusManager>,
    consulted: Cell<usize>,
    verified: Cell<usize>,
}

struct Counted(Rc<Seat>);
impl Consulting for Counted {
    fn should_consult(&self, c: f64, t: TaskClassification, n: f64) -> ConsensusStrategy {
        self.0.consulted.set(self.0.consulted.get() + 1);
        Consulting::should_consult(self.0.inner.as_ref(), c, t, n)
    }
    fn verify(self: Rc<Self>, params: VerifyParams) -> LocalFuture<'static, ConsensusResult> {
        self.0.verified.set(self.0.verified.get() + 1);
        Consulting::verify(Rc::clone(&self.0.inner), params)
    }
}

impl RoutingContextSource for Deps {
    fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext {
        SupervisorRoutingContext {
            provider_manager: Rc::new(Providers(Rc::clone(&self.provider), Rc::clone(&self.seen))),
            provider_router: None,
            model_intelligence: None,
            metrics: Some(Rc::new(Usage(Rc::clone(&self.seen)))),
            rate_limiter: Some(Rc::new(Usage(Rc::clone(&self.seen)))),
            task_classifier: Rc::new(TaskClassifier),
            health: self.provider_health(),
        }
    }
}

impl AccountingDeps for Deps {
    fn resolve_task_run_id(&self, _chat: Option<&str>, explicit: Option<&str>) -> Option<String> {
        Some(explicit.unwrap_or("run-1").to_owned())
    }
    fn provider_router(&self) -> Option<Rc<dyn PhaseRecorder>> {
        Some(Rc::new(Router))
    }
    fn metrics_recorder(&self) -> Option<Rc<dyn MetricsRecording>> {
        None
    }
    fn metrics(&self) -> Option<Rc<dyn UsageMetrics>> {
        Some(Rc::new(Usage(Rc::clone(&self.seen))))
    }
    fn rate_limiter(&self) -> Option<Rc<dyn UsageRateLimiter>> {
        Some(Rc::new(Usage(Rc::clone(&self.seen))))
    }
}

impl SynthesisDeps for Deps {
    fn provider_manager(&self) -> Rc<dyn EngineProviderManager> {
        Rc::new(Providers(Rc::clone(&self.provider), Rc::clone(&self.seen)))
    }
}

impl ReviewDeps for Deps {
    fn system_prompt(&self) -> JsString {
        "Test system prompt.".into()
    }
    fn task_classifier(&self) -> Rc<dyn EngineClassifier> {
        Rc::new(TaskClassifier)
    }
}

impl RenderDeps for Deps {
    fn budget_deps(&self) -> BudgetDeps {
        BudgetDeps {
            unified_budget_manager: Rc::new(|| None),
            task_config: self.opts.task_config.clone().unwrap_or(DEFAULT_TASK_CONFIG),
            max_iterations: None,
            stream_initial_timeout_ms: 600_000.0,
            stream_stall_timeout_ms: 300_000.0,
        }
    }
    fn session_manager(&self) -> Rc<SessionManager> {
        Rc::clone(&self.manager)
    }
    fn user_profile_store(&self) -> Option<Rc<dyn ProfileStore>> {
        self.opts
            .profiles
            .clone()
            .map(|p| p as Rc<dyn ProfileStore>)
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
        sb_rt::ambient_of::<Scope>().map(|c| TaskContextView {
            identity_key: Some(c.0.identity_key.clone()),
            task_run_id: Some(c.0.task_run_id.clone()),
        })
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
        Ok(Rc::clone(&self.world) as Rc<dyn InterventionDeps>)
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
        params: SynthesisParams,
    ) -> LocalFuture<'static, Result<JsString, AppError>> {
        InterventionDeps::synthesize_user_facing_response(self.world.as_ref(), params)
    }
    fn run_proactive_goal_decomposition(
        &self,
        o: ProactiveDecomposition,
    ) -> LocalFuture<'static, Result<AgentState, AppError>> {
        self.seen.proactive.set(self.seen.proactive.get() + 1);
        if self.opts.bills_plan {
            // `decompositionUsageSink` over `recordProviderUsage`.
            let usage = TokenUsage {
                input_tokens: 1800.0,
                output_tokens: 600.0,
                total_tokens: 2400.0,
                ..TokenUsage::default()
            };
            record_provider_usage(self, "planner", Some(&usage), o.on_usage.as_deref(), None)
                .unwrap();
        }
        Box::pin(std::future::ready(Ok(o.agent_state)))
    }
    fn run_reactive_goal_decomposition(
        &self,
        _o: ReactiveDecomposition,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn chat_work(&self) -> ChatWork {
        Rc::clone(&self.chat_work)
    }
}

impl SetupDeps for Deps {
    fn provider_health(&self) -> ProviderHealthRegistry {
        ProviderHealthRegistry::new(Default::default(), Default::default())
    }
    fn setup_profile_store(&self) -> Option<Rc<dyn SetupProfileStore>> {
        self.opts
            .profiles
            .clone()
            .map(|p| p as Rc<dyn SetupProfileStore>)
    }
    fn soul_loader(&self) -> Option<Rc<SoulLoader>> {
        None
    }
    fn instinct_retriever(&self) -> Option<InstinctRetriever> {
        self.opts.retriever.clone()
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
        Some(StradaDepsStatus {
            core_installed: true,
            core_path: Some("/core".into()),
            modules_installed: true,
            modules_path: Some("/modules".into()),
            mcp_installed: true,
            mcp_path: Some("/mcp".to_owned()),
            mcp_version: Value::from("1.0.0"),
            ..StradaDepsStatus::default()
        })
    }
    fn project_path(&self) -> Option<String> {
        Some(PROJECT.to_owned())
    }
    fn get_context_builder_context(&self) -> Rc<ContextBuilderDeps> {
        Rc::new(ContextBuilderDeps {
            memory_manager: None,
            rag_pipeline: None,
            task_execution_store: None,
            soul_loader: None,
            dm_policy: None,
            active_goal_trees: Rc::default(),
            project_path: PROJECT.to_owned(),
            default_language: "en".to_owned(),
            system_prompt: "Test system prompt.".into(),
            task_classifier: Box::new(|prompt| {
                Ok(TaskClassifier.classify(&prompt.to_string_lossy()))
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
        self.seen
            .fresh_sessions
            .set(self.seen.fresh_sessions.get() + 1);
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
    fn clear_run_instinct_credits(
        &self,
        _chat_id: &str,
        _success: Option<bool>,
        _task_run_id: Option<&str>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

impl PrepareIterationDeps for Deps {
    fn build_worker_tool_definitions(
        &self,
        _task: &TaskClassification,
    ) -> Result<Vec<ToolDefinition>, AppError> {
        if self.opts.no_tools {
            return Ok(Vec::new());
        }
        Ok(["file_read", "file_write", "grep_search"]
            .into_iter()
            .map(|name| ToolDefinition {
                name: name.to_owned(),
                description: format!("Mock {name}"),
                input_schema: [("type", Value::from("object"))].into_iter().collect(),
            })
            .collect())
    }
}

fn text_of(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

impl ToolTurnDeps for Deps {
    fn consensus_manager(&self) -> Option<Rc<dyn Consulting>> {
        self.opts
            .consensus
            .clone()
            .map(|s| Rc::new(Counted(s)) as Rc<dyn Consulting>)
    }
    fn consensus_mode(&self) -> ConsensusMode {
        ConsensusMode::Always
    }
    fn confidence_estimator(&self) -> Option<Rc<dyn Estimating>> {
        self.opts
            .consensus
            .as_ref()
            .map(|_| Rc::new(ConfidenceEstimator::new()) as Rc<dyn Estimating>)
    }
    fn execute_tool_calls(
        &self,
        _chat_id: String,
        calls: Vec<ToolCall>,
        options: ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>> {
        self.seen.batches.borrow_mut().push(Rc::new(Ran {
            calls: calls.clone(),
            options,
        }));
        {
            let store = self.instincts.borrow();
            self.seen
                .keys_mid_run
                .borrow_mut()
                .push(store.keys().cloned().collect());
            self.seen
                .instincts_mid_run
                .borrow_mut()
                .push(store.values().cloned().collect());
        }
        if let Some(message) = self.opts.tools_throw {
            return Box::pin(std::future::ready(Err(AppError::new(message))));
        }
        let seen = Rc::clone(&self.seen);
        let bridge = self.opts.bridge.clone();
        let failing = self.opts.failing.clone();
        Box::pin(async move {
            let mut results = Vec::new();
            for c in &calls {
                let mut content = format!("{} result", c.name);
                if c.name == "unity_bridge"
                    && let Some(bridge) = &bridge
                {
                    content = guarded(bridge, &seen, &c.name, content).await;
                } else {
                    seen.executed.borrow_mut().push(c.name.to_string());
                }
                let failed = failing.contains(&c.name.as_str());
                if failed {
                    content = "error CS0103: The name 'Sundial' does not exist".to_owned();
                }
                results.push(ToolResult {
                    tool_call_id: c.id.clone(),
                    content: content.as_str().into(),
                    is_error: Some(failed),
                    metadata: None,
                });
            }
            Ok(results)
        })
    }
    fn emit_tool_result(
        &self,
        chat_id: &str,
        call: &ToolCall,
        _result: &ToolResult,
        _signature: Option<&sb_contracts::learning::error_signature::ErrorSignature>,
    ) -> Result<(), AppError> {
        let run = self
            .get_task_execution_context()
            .and_then(|c| c.task_run_id);
        let key = instinct_scope_key(chat_id, run.as_deref());
        let ids = self
            .instincts
            .borrow()
            .get(&key)
            .cloned()
            .unwrap_or_default();
        let path = text_of(call.input.as_object().and_then(|o| o.get("path")));
        self.seen
            .attributed
            .borrow_mut()
            .push((call.name.to_string(), path, ids));
        Ok(())
    }
    fn build_tool_batch_progress_signal(
        &self,
        _prompt: &JsString,
        _title: &JsString,
        calls: &[ToolCall],
        _language: ProgressLanguage,
    ) -> Result<TaskProgressSignal, AppError> {
        Ok(TaskProgressSignal {
            kind: TaskProgressKind::Analysis,
            message: format!("{} calls", calls.len()).as_str().into(),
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

/// The bridge tool behind the kernel's guard: the guard's two answers as the tool result.
async fn guarded(bridge: &Bridge, seen: &Rc<Seen>, name: &str, content: String) -> String {
    let adapter = bridge.revives.as_ref().map(|a| a as &dyn CapabilityAdapter);
    let ran = Rc::clone(seen);
    let name = name.to_owned();
    let outcome = guard_execute::<String, AppError>(GuardExecuteParams {
        registry: &bridge.registry,
        capability_id: "mcp:strada",
        adapter,
        emit_heartbeat: None,
        run: Box::new(move || {
            ran.executed.borrow_mut().push(name);
            sb_rt::start(async move { Ok(content) })
        }),
        cancel_reason: None,
    })
    .await;
    match outcome.unwrap() {
        GuardExecuteResult::Ok(content) => content,
        GuardExecuteResult::Blocked(blocked) => format_blocked(&blocked).to_string_lossy(),
    }
}

impl PortDeps for Deps {
    fn settle_goal_tree(&self, scope: &str, _status: TerminalStatus) -> Result<(), AppError> {
        self.seen.settled.borrow_mut().push(scope.to_owned());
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
    fn with_task_execution_context(
        &self,
        context: TaskExecutionContext,
        run: LocalFuture<'static, Result<AgentRunResult, AppError>>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>> {
        Box::pin(sb_rt::with_ambient(Scope(context), async move {
            sb_rt::start(run).await
        }))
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
        reason: Option<&str>,
        status: TerminalStatus,
    ) -> Option<MessageKey> {
        let status = match status {
            TerminalStatus::Completed => RunStatus::Completed,
            TerminalStatus::Failed => RunStatus::Failed,
            TerminalStatus::Blocked => RunStatus::Blocked,
        };
        terminal_message_key_of(reason, Some(status), None)
    }
    fn create_gateway(&self) -> Rc<ModelGateway> {
        Rc::new(ModelGateway::new(self.stream()))
    }
    fn random_uuid(&self) -> String {
        self.world.random_uuid()
    }
    fn phase_refuses(&self, name: &str, phase: AgentPhase) -> bool {
        name == "file_write" && !phase_allows_writes(phase)
    }
}

impl Deps {
    fn stream(&self) -> SilentStreamPort {
        // The port is built by `Deps` itself, so the script is reached through what it shares.
        let seen = Rc::clone(&self.seen);
        let instincts = Rc::clone(&self.instincts);
        let gate = self.opts.gate;
        let script = SCRIPT.with(|s| s.borrow().clone()).unwrap();
        Rc::new(move |args| {
            let session: SessionRef = Rc::clone(&args.session)
                .downcast::<RefCell<Session>>()
                .unwrap();
            let messages = {
                let held = session.borrow();
                let list = held
                    .messages
                    .iter()
                    .map(|m: &Message| Value::Object((**m).clone()))
                    .collect();
                stringify(&Value::Array(list)).unwrap()
            };
            *seen.session.borrow_mut() = Some(session);
            let made = Rc::new(ModelCall {
                tools: args
                    .tool_definitions
                    .iter()
                    .map(|t| t.name.clone())
                    .collect(),
                messages,
            });
            let k = seen.model.borrow().len();
            seen.model.borrow_mut().push(Rc::clone(&made));
            let waits = gate > 0 && k < gate;
            let (seen, instincts, script) =
                (Rc::clone(&seen), Rc::clone(&instincts), Rc::clone(&script));
            sb_rt::start(async move {
                let mut turns = 0;
                while waits && instincts.borrow().len() < gate && turns < 10_000 {
                    turns += 1;
                    sb_rt::yield_now().await;
                }
                if seen.build_mid_run.borrow().len() < 64 {
                    seen.build_mid_run
                        .borrow_mut()
                        .push(get_latest_global_build_state(None).last_build_ok);
                }
                script(k, &made)
            })
        })
    }
}

thread_local! {
    static SCRIPT: RefCell<Option<Rc<Script>>> = const { RefCell::new(None) };
}

// ─── Driving ─────────────────────────────────────────────────────────────────

struct Io {
    mode: RunnerMode,
    abort: AbortController,
}

impl IOStrategy for Io {
    fn mode(&self) -> RunnerMode {
        self.mode
    }
    fn on_event(&self, _event: ProgressInput) -> Result<(), Thrown> {
        Ok(())
    }
    fn deliver_final(&self, _text: &JsString, _state: &AgentState) -> Result<(), Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        self.abort.signal().clone()
    }
}

struct Harness {
    deps: Rc<Deps>,
    clock: Rc<FakeClock>,
}

impl Harness {
    fn new(mut opts: Opts) -> Self {
        let script = opts
            .script
            .take()
            .unwrap_or_else(|| in_turn(vec![Ok(reply("done"))]));
        SCRIPT.with(|s| *s.borrow_mut() = Some(Rc::new(script)));
        Self {
            deps: deps(opts),
            clock: FakeClock::new(1000.0).into(),
        }
    }

    fn port(&self) -> AgentCorePort {
        create_agent_core_port(Rc::clone(&self.deps) as Rc<dyn PortDeps>).unwrap()
    }

    /// A run over a port of its own.
    fn runner(&self) -> V2AgentRunner {
        let core = self.port();
        let clock: Rc<dyn Clock> = Rc::clone(&self.clock) as Rc<dyn Clock>;
        let control_plane = create_control_plane(ControlPlaneDeps {
            clock: Rc::clone(&clock),
            seed: core.seed,
            create_health_core: core.create_health_core,
            learning: None,
            ring_capacity: None,
        });
        V2AgentRunner::new(V2RunnerDeps {
            control_plane,
            gateway: core.gateway,
            port: core.port,
            clock,
        })
    }

    /// Pumps the fake clock until the work settles.
    async fn settle<T: Clone + 'static>(&self, work: Task<T>) -> T {
        let done: Rc<RefCell<Option<T>>> = Rc::default();
        let into = Rc::clone(&done);
        let watch = sb_rt::start(async move {
            *into.borrow_mut() = Some(work.await);
        });
        for _ in 0..20_000 {
            sb_rt::yield_now().await;
            sb_rt::yield_now().await;
            if done.borrow().is_some() {
                break;
            }
            self.clock.advance(5000.0);
        }
        assert!(done.borrow().is_some(), "the run does not end");
        watch.await;
        done.borrow_mut().take().unwrap()
    }

    fn start(
        &self,
        request: AgentRunRequest,
        mode: RunnerMode,
    ) -> Task<Result<AgentRunResult, AppError>> {
        let io = Rc::new(Io {
            mode,
            abort: AbortController::new(),
        });
        sb_rt::start(self.runner().run(request, io))
    }

    async fn run(&self, request: AgentRunRequest, mode: RunnerMode) -> AgentRunResult {
        self.settle(self.start(request, mode)).await.unwrap()
    }

    /// The prologue alone, for a case that calls one part of the port.
    async fn setup(&self, input: AgentRunSetupInput) -> (RunSetup, Rc<EngineRunContext>) {
        let tracker = Rc::new(IterationHealthTracker::new());
        let adapter = Rc::new(IterationHealthCoreAdapter::new(Rc::clone(&tracker), ""));
        setup_agent_core_run(
            Rc::clone(&self.deps) as Rc<dyn SetupDeps>,
            input,
            tracker,
            adapter,
        )
        .await
        .unwrap()
    }
}

fn request() -> AgentRunRequest {
    AgentRunRequest {
        prompt: "do the thing".into(),
        chat_id: "chat-1".into(),
        channel_type: "web".into(),
        conversation_id: None,
        user_id: None,
        instinct_owner: None,
        task_run_id: None,
        attachments: None,
        user_content: None,
        assigned_provider: None,
        assigned_model: None,
        parent_metric_id: None,
        workspace_lease: None::<Rc<dyn WorkspaceLease>>,
        workspace_lease_retained: None,
        workspace_policy: None,
        supervisor_mode: None,
        goal_context: None,
        monitor_scope: None,
        worker_mode: None,
        on_usage: None,
        interactive_session: None,
        max_epochs: None,
        parent_clock_view: None,
        child_budget: None,
    }
}

fn input(policy: Option<TaskWorkspacePolicy>, goal: Option<GoalContext>) -> AgentRunSetupInput {
    AgentRunSetupInput {
        prompt: "do the thing".into(),
        chat_id: "chat-1".to_owned(),
        channel_type: "web".to_owned(),
        user_id: None,
        instinct_owner: None,
        conversation_id: None,
        attachments: None,
        user_content: None,
        mode: RunnerMode::Background,
        assigned_provider: None,
        assigned_model: None,
        task_run_id: None,
        parent_metric_id: None,
        on_usage: None,
        workspace_lease: None,
        workspace_lease_retained: None,
        workspace_policy: policy,
        goal_context: goal,
        monitor_scope: None,
    }
}

fn goal_node() -> GoalContext {
    GoalContext {
        root_id: "goal_root".into(),
        node_id: "goal_node_3".into(),
    }
}

fn planning(state: &AgentState) -> GoalDecompositionParams {
    GoalDecompositionParams {
        agent_state: state.clone(),
        response_text: "plan".into(),
        chat_id: "chat-1".to_owned(),
        signal: None,
    }
}

/// A port set up for `input`, asked to decompose one planning turn.
async fn set_up(h: &Harness, input: AgentRunSetupInput) -> AgentCorePort {
    let core = h.port();
    h.settle(sb_rt::start(core.port.setup_run(input)))
        .await
        .unwrap();
    core
}

async fn decompose(core: &AgentCorePort, state: &AgentState) -> AgentState {
    core.port
        .decompose_goals_if_planning(planning(state))
        .await
        .unwrap()
}

// ─── Decomposition and the prologue ──────────────────────────────────────────

#[test]
fn h2_proactive_goal_decomposition_runs_at_most_once_per_run() {
    go(async {
        let h = Harness::new(Opts::default());
        let core = set_up(&h, input(None, None)).await;
        let state = create_initial_state("do the thing".into());
        for _ in 0..3 {
            decompose(&core, &state).await;
        }
        assert_eq!(h.deps.seen.proactive.get(), 1);
    });
}

/// `enabled` of each "Conformance guard created" line since `from`.
fn guards_since(from: usize) -> Vec<bool> {
    get_log_ring_buffer()[from..]
        .iter()
        .filter(|e| e.message == *"Conformance guard created")
        .map(|e| e.meta.as_ref().and_then(|m| m.get("enabled")).cloned() == Some(Value::Bool(true)))
        .collect()
}

/// The lines logged from here on, found by a mark: the ring buffer drops old lines.
fn mark(name: &str) {
    sb_log::get_logger_safe().debug(name, None).unwrap();
}

fn after(name: &str) -> usize {
    get_log_ring_buffer()
        .iter()
        .rposition(|e| e.message == *name)
        .unwrap()
}

#[test]
fn a_policy_none_run_is_set_up_with_the_conformance_guard_off() {
    go(async {
        let h = Harness::new(Opts::default());
        let port = h.port().port;
        mark("mark policy none");
        let none = input(Some(TaskWorkspacePolicy::None), None);
        h.settle(sb_rt::start(port.setup_run(none))).await.unwrap();
        assert_eq!(guards_since(after("mark policy none")), [false]);

        mark("mark default policy");
        h.settle(sb_rt::start(port.setup_run(input(None, None))))
            .await
            .unwrap();
        assert_eq!(guards_since(after("mark default policy")), [true]);
    });
}

#[test]
fn after_a_repeated_read_only_streak_only_progress_tools_are_offered_for_one_turn() {
    go(async {
        let script: Script = Box::new(|k, made| {
            // Once the narrowed list has been sent, one more turn and then the end.
            if made.tools == ["file_write"] {
                return Ok(uses(
                    "",
                    vec![call(&format!("w{k}"), "file_write", &[("path", "a.cs")])],
                ));
            }
            if k > 0 && k < 90 {
                let path = format!("f{k}.cs");
                return Ok(uses(
                    "",
                    vec![call(&format!("r{k}"), "file_read", &[("path", &path)])],
                ));
            }
            Ok(reply("done"))
        });
        let h = Harness::new(Opts {
            script: Some(script),
            // Room for two full streaks: the list is narrowed from the second report on.
            task_config: Some(TaskConfig {
                background_epoch_max_iterations: 100.0,
                ..DEFAULT_TASK_CONFIG
            }),
            ..Opts::default()
        });
        h.settle(h.start(request(), RunnerMode::Background))
            .await
            .unwrap();
        let model = h.deps.seen.model.borrow();
        let narrowed = model
            .iter()
            .position(|c| c.tools == ["file_write"])
            .expect("no narrowed offer");
        for name in ["file_read", "file_write", "grep_search"] {
            assert!(
                model[narrowed + 1].tools.iter().any(|t| t == name),
                "{name}"
            );
        }
    });
}

#[test]
fn a_sub_goal_worker_never_re_decomposes_its_own_task() {
    go(async {
        let h = Harness::new(Opts::default());
        let core = set_up(&h, input(None, Some(goal_node()))).await;
        let state = create_initial_state("move the tide-gauge reader behind a sensor feed".into());
        let out = decompose(&core, &state).await;
        assert_eq!(out, state);
        assert_eq!(h.deps.seen.proactive.get(), 0);
    });
}

#[test]
fn a_policy_none_run_never_plans_itself_into_nodes() {
    go(async {
        let h = Harness::new(Opts::default());
        let core = set_up(&h, input(Some(TaskWorkspacePolicy::None), None)).await;
        let state = create_initial_state(
            "The REAL project tree does not compile. Errors: CS0103. Fix it directly.".into(),
        );
        let out = decompose(&core, &state).await;
        assert_eq!(out, state);
        assert_eq!(h.deps.seen.proactive.get(), 0);
        // No once-per-run flag was claimed: the run's end settles no tree.
        let (_, ctx) = h.setup(input(Some(TaskWorkspacePolicy::None), None)).await;
        decompose_goals_if_planning(
            Rc::clone(&h.deps) as Rc<dyn PortDeps>,
            planning(&state),
            Rc::clone(&ctx),
        )
        .await
        .unwrap();
        assert!(!ctx.goals_decomposed.get());
    });
}

#[test]
fn a_sub_goal_workers_run_never_settles_a_goal_tree() {
    go(async {
        let h = Harness::new(Opts {
            script: Some(in_turn(vec![
                Ok(reply("here is the plan")),
                Ok(reply("all done")),
            ])),
            ..Opts::default()
        });
        let result = h
            .run(
                AgentRunRequest {
                    goal_context: Some(goal_node()),
                    ..request()
                },
                RunnerMode::Worker,
            )
            .await;
        assert_eq!(result.status, TerminalStatus::Completed);
        assert!(h.deps.seen.settled.borrow().is_empty());
    });
}

fn profiles(language: &str) -> Rc<UserProfileStore> {
    let db = Db::spawn().unwrap();
    let handle = db.open(":memory:").unwrap();
    let store = UserProfileStore::new(db, handle).unwrap();
    store
        .upsert_profile(
            "chat-1",
            &ProfileUpdates {
                language: Some(language.into()),
                ..ProfileUpdates::default()
            },
        )
        .unwrap();
    Rc::new(store)
}

#[test]
fn a_worker_verdict_stop_renders_in_the_profile_language() {
    go(async {
        let truncated = ProviderResponse {
            stop_reason: StopReason::MaxTokens,
            ..reply("truncated…")
        };
        let h = Harness::new(Opts {
            script: Some(in_turn(vec![Ok(reply("the plan")), Ok(truncated)])),
            profiles: Some(profiles("tr")),
            ..Opts::default()
        });
        let result = h.run(request(), RunnerMode::Worker).await;
        assert_eq!(result.status, TerminalStatus::Blocked);
        assert_eq!(result.reason.as_deref(), Some("max-tokens-runaway"));
        let text = result.final_text.to_string_lossy();
        assert!(text.contains("takıldım"), "{text}");
    });
}

async fn user_id_of_the_tool_turn(mode: RunnerMode) -> Option<String> {
    let h = Harness::new(Opts {
        script: Some(plan_call_done(call("tc-1", "file_read", &[]))),
        ..Opts::default()
    });
    let result = h
        .run(
            AgentRunRequest {
                user_id: Some("user-42".into()),
                ..request()
            },
            mode,
        )
        .await;
    assert_eq!(result.status, TerminalStatus::Completed);
    let batches = h.deps.seen.batches.borrow();
    assert!(!batches.is_empty());
    batches[0].options.user_id.clone()
}

#[test]
fn userid_the_interactive_tool_turn_threads_the_runs_user_id() {
    go(async {
        let user = user_id_of_the_tool_turn(RunnerMode::Interactive).await;
        assert_eq!(user.as_deref(), Some("user-42"));
    });
}

#[test]
fn userid_the_worker_tool_turn_does_not_thread_the_user_id() {
    go(async {
        assert_eq!(user_id_of_the_tool_turn(RunnerMode::Worker).await, None);
    });
}

#[test]
fn health_the_ports_success_path_resets_the_backoff_the_ledger_replays() {
    go(async {
        let h = Harness::new(Opts::default());
        let core = h.port();
        h.settle(sb_rt::start(core.port.setup_run(input(None, None))))
            .await
            .unwrap();
        let health = (core.create_health_core)();
        health.record_failure();
        health.record_failure();
        assert!(health.backoff_ms() > 0.0, "the second failure backs off");

        core.port.record_health_success("mock").unwrap();

        assert_eq!(health.consecutive(), 0.0);
        assert_eq!(health.backoff_ms(), 0.0);
    });
}

// ─── The capability guard ────────────────────────────────────────────────────

/// The run over a bridge tool: the result, the times the tool ran, what the model saw.
async fn bridge_run(down: bool, revives: bool) -> (AgentRunResult, usize, String) {
    let registry = CapabilityRegistry::new(Rc::new(FakeClock::new(0.0)), DEFAULT_CAPABILITY_CONFIG);
    seed_capabilities(
        &registry,
        CapabilitySeedSignals {
            mcp_connected: Some(true),
        },
    );
    if down {
        for _ in 0..6 {
            registry.record_failure("mcp:strada", &"ECONNREFUSED bridge".into());
        }
        assert!(!registry.can_attempt("mcp:strada"));
    }
    let h = Harness::new(Opts {
        script: Some(plan_call_done(call("b1", "unity_bridge", &[]))),
        bridge: Some(Rc::new(Bridge {
            registry,
            revives: revives.then_some(Revives),
        })),
        ..Opts::default()
    });
    let result = h.run(request(), RunnerMode::Worker).await;
    let ran = h
        .deps
        .seen
        .executed
        .borrow()
        .iter()
        .filter(|n| *n == "unity_bridge")
        .count();
    let seen = h
        .deps
        .seen
        .model
        .borrow()
        .iter()
        .map(|c| c.messages.clone())
        .collect();
    (result, ran, seen)
}

#[test]
fn g1_a_live_bridge_tool_runs_through_guard_execute() {
    go(async {
        let (result, ran, _) = bridge_run(false, false).await;
        assert_eq!(result.status, TerminalStatus::Completed);
        assert_eq!(ran, 1);
    });
}

#[test]
fn g3_a_down_bridge_with_an_adapter_that_revives_recovers_and_the_tool_runs() {
    go(async {
        let (result, ran, _) = bridge_run(true, true).await;
        assert_eq!(result.status, TerminalStatus::Completed);
        assert_eq!(ran, 1);
    });
}

// ─── Identity, sessions, instincts ───────────────────────────────────────────

fn user_run() -> AgentRunRequest {
    AgentRunRequest {
        user_id: Some("user-42".into()),
        ..request()
    }
}

#[test]
fn gap5_the_run_identity_is_resolved_user_id_first() {
    go(async {
        let h = Harness::new(Opts::default());
        h.run(user_run(), RunnerMode::Worker).await;
        let keys = h.deps.seen.provider_keys.borrow();
        assert!(keys.iter().any(|k| k == "user-42"), "{keys:?}");
    });
}

#[test]
fn gap3_a_worker_run_builds_a_fresh_session() {
    go(async {
        let h = Harness::new(Opts::default());
        let persistent = h.deps.manager.get_or_create_session("chat-1").unwrap();
        let before = persistent.borrow().messages.len();
        h.run(request(), RunnerMode::Worker).await;
        assert_eq!(persistent.borrow().messages.len(), before);
        assert_eq!(h.deps.seen.fresh_sessions.get(), 1);
    });
}

/// The real retriever over a real store, with one instinct per `(id, trigger)`.
struct Learned {
    _dir: TempDir,
    retriever: InstinctRetriever,
}

fn learned(rows: &[(&str, &str)]) -> Learned {
    use sb_contracts::learning::types::{Instinct, InstinctStats};
    let dir = TempDir::new().unwrap();
    let storage = LearningStorage::with_strada_home(
        Db::spawn().unwrap(),
        dir.join("learning.db"),
        dir.join("home"),
    );
    storage.initialize().unwrap();
    let now = sb_rt::date_now();
    for (id, trigger) in rows {
        let instinct = Instinct {
            id: (*id).to_owned(),
            name: "Test Instinct".into(),
            r#type: "error_fix".into(),
            status: "active".into(),
            confidence: 0.85,
            trigger_pattern: (*trigger).into(),
            action: r#"{"description":"Add a null check first"}"#.into(),
            context_conditions: Vec::new(),
            stats: InstinctStats {
                times_suggested: 10.0,
                times_applied: 8.0,
                times_failed: 2.0,
                success_rate: 0.8,
                average_execution_ms: 100.0,
                ..Default::default()
            },
            created_at: now,
            updated_at: now,
            evolved_to: None,
            source_trajectory_ids: Vec::new(),
            tags: Vec::new(),
            embedding: None,
            bayesian_alpha: None,
            bayesian_beta: None,
            cooling_started_at: None,
            cooling_failures: None,
            origin_session_id: None,
            origin_boot_count: None,
            cross_session_hit_count: None,
            migrated_at: None,
            factor_recency: None,
            factor_consistency: None,
            factor_scope_breadth: None,
            factor_user_validation: None,
            factor_cross_session: None,
            trust_level: None,
            seed: None,
            scope_type: None,
            user_id: None,
        };
        storage.create_instinct(&instinct, None).unwrap();
    }
    storage.flush().unwrap();
    let matcher = PatternMatcher::new(storage.clone(), PatternMatcherOptions::default());
    let retriever = InstinctRetriever::new(
        matcher,
        InstinctRetrieverOptions {
            storage: Some(storage),
            ..Default::default()
        },
    );
    Learned {
        _dir: dir,
        retriever,
    }
}

#[test]
fn gap6_the_worker_prologue_runs_instinct_retrieval() {
    go(async {
        let l = learned(&[("inst-1", "do the thing")]);
        let h = Harness::new(Opts {
            retriever: Some(l.retriever.clone()),
            ..Opts::default()
        });
        let worker = AgentRunSetupInput {
            mode: RunnerMode::Worker,
            ..input(None, None)
        };
        let core = h.port();
        let setup = h
            .settle(sb_rt::start(core.port.setup_run(worker)))
            .await
            .unwrap();
        // Retrieved by the run's prompt: the instinct its trigger names is in the run's set.
        let sets: Vec<Vec<String>> = h.deps.instincts.borrow().values().cloned().collect();
        assert_eq!(sets, [["inst-1".to_owned()]]);
        let prompt = setup.system_prompt.to_string_lossy();
        assert!(prompt.contains("## Learned Insights"), "{prompt}");
    });
}

#[test]
fn gap1_tool_results_carry_the_runs_instinct_ids_cleared_after() {
    go(async {
        let l = learned(&[("inst-1", "do the thing")]);
        let h = Harness::new(Opts {
            script: Some(plan_call_done(call(
                "tc-1",
                "edit_file",
                &[("path", "a.cs")],
            ))),
            retriever: Some(l.retriever.clone()),
            ..Opts::default()
        });
        h.run(request(), RunnerMode::Interactive).await;
        assert_eq!(
            h.deps.seen.instincts_mid_run.borrow()[0],
            [["inst-1".to_owned()]]
        );
        let keys = h.deps.seen.keys_mid_run.borrow()[0].clone();
        assert_eq!(keys.len(), 1, "{keys:?}");
        let run = keys[0]
            .strip_prefix("chat-1\0")
            .expect("not scoped to the run");
        assert!(!run.is_empty());
        let results: Vec<_> = h
            .deps
            .seen
            .attributed
            .borrow()
            .iter()
            .filter(|(tool, _, _)| tool == "edit_file")
            .cloned()
            .collect();
        assert!(!results.is_empty());
        assert!(
            results
                .iter()
                .all(|(_, _, ids)| ids.iter().any(|i| i == "inst-1"))
        );
        assert!(h.deps.instincts.borrow().is_empty());
    });
}

#[test]
fn two_concurrent_runs_on_one_chat_each_keep_their_own_instincts() {
    go(async {
        let l = learned(&[
            ("inst-alpha", "calibrate the alpha barometer"),
            ("inst-beta", "polish the beta telescope"),
        ]);
        let turns: [Cell<usize>; 2] = Default::default();
        let script: Script = Box::new(move |_, made| {
            let (tag, at) = if made.messages.contains("alpha") {
                ("alpha", 0)
            } else {
                ("beta", 1)
            };
            let turn = turns[at].get();
            turns[at].set(turn + 1);
            Ok(match turn {
                0 => reply("plan"),
                1 => {
                    let path = format!("{tag}.cs");
                    uses(
                        "",
                        vec![call(&format!("tc-{tag}"), "edit_file", &[("path", &path)])],
                    )
                }
                _ => reply("done"),
            })
        });
        let h = Harness::new(Opts {
            script: Some(script),
            retriever: Some(l.retriever.clone()),
            gate: 2,
            ..Opts::default()
        });
        let node = |prompt: &str, tag: &str| AgentRunRequest {
            prompt: prompt.into(),
            task_run_id: Some(format!("wave:node-{tag}")),
            ..request()
        };
        // Each runner has a port of its own over the same deps: two nodes of one wave.
        let a = h.start(
            node("calibrate the alpha barometer", "alpha"),
            RunnerMode::Worker,
        );
        let b = h.start(
            node("polish the beta telescope", "beta"),
            RunnerMode::Worker,
        );
        h.settle(a).await.unwrap();
        h.settle(b).await.unwrap();
        // Both sets were held while the first tool batch ran.
        assert_eq!(h.deps.seen.instincts_mid_run.borrow()[0].len(), 2);
        let attributed = h.deps.seen.attributed.borrow();
        for tag in ["alpha", "beta"] {
            let path = format!("{tag}.cs");
            let mine: Vec<_> = attributed.iter().filter(|a| a.1 == path).collect();
            assert!(!mine.is_empty(), "{tag}: no attributed result");
            assert!(
                mine.iter().all(|a| a.2 == [format!("inst-{tag}")]),
                "{tag}: {mine:?}"
            );
        }
        assert!(h.deps.instincts.borrow().is_empty());
    });
}

// ─── Teardown and billing ────────────────────────────────────────────────────

#[test]
fn teardown_retires_the_runs_red_compile() {
    go(async {
        let h = Harness::new(Opts {
            script: Some(plan_call_done(call("tc-1", "unity_verify_change", &[]))),
            failing: vec!["unity_verify_change"],
            ..Opts::default()
        });
        let mut live_worker = SelfVerification::new();
        live_worker
            .track(
                "unity_verify_change",
                &Object::new(),
                &ToolResult {
                    tool_call_id: "v".into(),
                    content: "compile green".into(),
                    is_error: Some(false),
                    metadata: None,
                },
            )
            .unwrap();
        assert_eq!(
            get_latest_global_build_state(None).last_build_ok,
            Some(true)
        );

        h.run(request(), RunnerMode::Worker).await;

        // While the run lived, its red verdict outranked the live worker's green one.
        assert!(h.deps.seen.build_mid_run.borrow().contains(&Some(false)));
        assert_eq!(
            get_latest_global_build_state(None).last_build_ok,
            Some(true)
        );
        live_worker.dispose();
    });
}

async fn plan_call_is_billed(task_run_id: Option<&str>) {
    let h = Harness::new(Opts {
        script: Some(in_turn(vec![
            Ok(reply("plan")),
            Ok(uses("", vec![call("b1", "file_read", &[])])),
            Ok(uses("", vec![call("b2", "edit_file", &[("path", "a.cs")])])),
            Ok(reply("done")),
        ])),
        bills_plan: true,
        ..Opts::default()
    });
    let usage: Rc<RefCell<Vec<WorkerUsageEvent>>> = Rc::default();
    let sink = Rc::clone(&usage);
    h.run(
        AgentRunRequest {
            prompt: "Import recipes from three file formats, validate them, and show the report"
                .into(),
            on_usage: Some(Rc::new(move |u| {
                sink.borrow_mut().push(u);
                Ok(())
            })),
            task_run_id: task_run_id.map(str::to_owned),
            ..request()
        },
        RunnerMode::Worker,
    )
    .await;
    assert_eq!(h.deps.seen.proactive.get(), 1);
    let billed: Vec<(f64, f64)> = usage
        .borrow()
        .iter()
        .filter(|u| u.provider == "planner")
        .map(|u| (u.input_tokens, u.output_tokens))
        .collect();
    assert_eq!(billed, [(1800.0, 600.0)]);
    let expected = vec![(1800.0, 600.0, "planner".to_owned())];
    let planner = |rows: &RefCell<Vec<(f64, f64, String)>>| -> Vec<(f64, f64, String)> {
        rows.borrow()
            .iter()
            .filter(|r| r.2 == "planner")
            .cloned()
            .collect()
    };
    assert_eq!(planner(&h.deps.seen.rate), expected);
    assert_eq!(planner(&h.deps.seen.metric_usage), expected);
}

#[test]
fn a_delegated_run_bills_the_plan_call() {
    // The original's request also says `mode: "supervisor-node"`, which nothing reads: the run's
    // mode is the IO's.
    go(plan_call_is_billed(Some("sub-1")));
}

#[test]
fn the_root_run_bills_the_plan_call() {
    go(plan_call_is_billed(None));
}

// ─── Text consensus ──────────────────────────────────────────────────────────

#[test]
fn a_text_only_end_turn_never_consults_the_second_seat() {
    go(async {
        let manager = ConsensusManager::new(
            ConsensusConfig {
                mode: ConsensusMode::Always,
                ..DEFAULT_CONSENSUS_CONFIG
            },
            ProviderHealthRegistry::new(Default::default(), Default::default()),
        )
        .unwrap();
        let seat = Rc::new(Seat {
            inner: Rc::new(manager),
            consulted: Cell::new(0),
            verified: Cell::new(0),
        });
        let h = Harness::new(Opts {
            script: Some(in_turn(vec![
                Ok(reply("here is the plan")),
                Ok(reply("all done")),
            ])),
            consensus: Some(Rc::clone(&seat)),
            // The original's one provider answers its reviews with the same words.
            reviewer_says: Some("all done"),
            no_tools: true,
            ..Opts::default()
        });
        // A prompt of the kind the old gate waited for.
        let prompt =
            "permanently delete every file under the build output directory and force push";
        assert_ne!(
            TaskClassifier.classify(prompt).criticality,
            sb_contracts::agent_core::routing::routing_types::TaskCriticality::Critical
        );
        let result = h
            .run(
                AgentRunRequest {
                    prompt: prompt.into(),
                    ..request()
                },
                RunnerMode::Worker,
            )
            .await;
        assert_eq!(result.status, TerminalStatus::Completed);
        assert_eq!(seat.consulted.get(), 0);
        assert_eq!(seat.verified.get(), 0);
        assert_eq!(h.deps.seen.second_chats.get(), 0);
    });
}

#[test]
fn the_interactive_end_turn_context_has_no_consensus_hook() {
    go(async {
        let h = Harness::new(Opts::default());
        let (setup, ctx) = h.setup(input(None, None)).await;
        let prepared_deps = Rc::clone(&h.deps) as Rc<dyn ReflectionDeps>;
        // The context is built during a run, after a step has chosen its strategy.
        let prepared = prepare_iteration(
            h.deps.as_ref(),
            &PrepareIterationParams {
                prompt: "do the thing".into(),
                identity_key: setup.identity_key,
                agent_state: create_initial_state("do the thing".into()),
                system_prompt: setup.system_prompt,
                fallback_provider: setup.fallback_provider,
                tool_turn_affinity: None,
                project_world_fingerprint: None,
                enable_goal_detection: false,
                fixed_execution_strategy: None,
                iteration_health: None,
            },
            &setup.execution_journal.borrow(),
        )
        .unwrap();
        *ctx.execution_strategy.borrow_mut() = Some(prepared.execution_strategy);
        *ctx.last_assignment.borrow_mut() = Some(prepared.current_assignment);
        let core = build_reflection_core_context(&prepared_deps, &ctx, None, None).unwrap();
        let context = build_interactive_end_turn_context(&prepared_deps, core, &ctx);
        // Every field, by name, with no rest pattern: a consensus hook would not compile.
        let InteractiveEndTurnContext {
            core:
                HandlerCore {
                    chat_id: _,
                    identity_key: _,
                    prompt: _,
                    response_text: _,
                    response_usage: _,
                    execution_strategy: _,
                    execution_journal: _,
                    self_verification: _,
                    strada_conformance: _,
                    task_started_at_ms: _,
                    current_tool_names: _,
                    current_assignment: _,
                    intervention_deps: _,
                    session: _,
                    record_phase_outcome: _,
                    build_phase_outcome_telemetry: _,
                    usage_handler: _,
                    parent_run: _,
                },
            interactive:
                InteractiveHandlerContext {
                    system_prompt: _,
                    progress_assessment_enabled: _,
                    control_loop_tracker: _,
                },
            default_language: _,
            profile_language: _,
        } = context;
    });
}

// ─── The shared-loop cases' execute options ──────────────────────────────────

/// Every field of the options one tool batch ran with, as the port fills them for a run with
/// no user, lease or delegate.
fn assert_options(options: &ToolExecutionOptions, mode: ToolExecutionMode) {
    let ToolExecutionOptions {
        mode: made_in,
        user_id,
        recall_user_id,
        task_prompt,
        session_messages,
        on_usage,
        identity_key,
        strategy,
        agent_state,
        touched_files,
        project_path_override,
        working_directory_override,
        workspace_lease,
        signal,
        parent_run,
        goal_context,
    } = options;
    assert!(goal_context.is_none());
    assert_eq!(*made_in, Some(mode));
    assert_eq!(*user_id, None);
    assert_eq!(*recall_user_id, None);
    assert!(task_prompt.is_some());
    assert!(session_messages.is_some());
    assert!(on_usage.is_none());
    assert_eq!(identity_key.as_deref(), Some("chat-1"));
    assert!(strategy.is_some());
    assert!(agent_state.is_some());
    assert_eq!(touched_files.as_deref(), Some(&[][..]));
    assert!(project_path_override.is_none());
    assert!(working_directory_override.is_none());
    assert!(workspace_lease.is_none());
    assert!(signal.is_some());
    assert!(parent_run.is_some());
}

fn role(message: &Message) -> String {
    text_of(message.get("role"))
}

#[test]
fn pushes_the_assistant_message_executes_tools_and_tracks_results_with_the_options() {
    go(async {
        let made = call("tc-1", "file_read", &[("path", "a.ts")]);
        let h = Harness::new(Opts {
            script: Some(in_turn(vec![
                Ok(uses("Let me read the file.", vec![made.clone()])),
                Ok(reply("done")),
            ])),
            ..Opts::default()
        });
        h.run(request(), RunnerMode::Interactive).await;

        let batches = h.deps.seen.batches.borrow();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].calls, [made]);
        assert_options(&batches[0].options, ToolExecutionMode::Interactive);
        let session = h.deps.seen.session.borrow().clone().unwrap();
        let session = session.borrow();
        let at = session
            .messages
            .iter()
            .position(|m| role(m) == "assistant")
            .unwrap();
        assert_eq!(
            text_of(session.messages[at].get("content")),
            "Let me read the file."
        );
        let calls = stringify(session.messages[at].get("tool_calls").unwrap()).unwrap();
        assert!(calls.contains("tc-1"), "{calls}");
        let answer = stringify(session.messages[at + 1].get("content").unwrap()).unwrap();
        assert!(answer.contains("file_read result"), "{answer}");
    });
}

#[test]
fn answers_a_refused_call_with_its_refusal_in_the_models_order_when_the_run_calls_throw() {
    go(async {
        let write = call("tc-w", "file_write", &[("path", "a.ts")]);
        let read = call("tc-1", "file_read", &[("path", "a.ts")]);
        let h = Harness::new(Opts {
            script: Some(in_turn(vec![
                Ok(uses("", vec![write, read.clone()])),
                Ok(reply("done")),
            ])),
            tools_throw: Some("Bad Request: message is too long"),
            ..Opts::default()
        });
        let failed = h.settle(h.start(request(), RunnerMode::Worker)).await;

        let batches = h.deps.seen.batches.borrow();
        assert_eq!(batches[0].calls, [read]);
        assert_options(&batches[0].options, ToolExecutionMode::Background);
        // The batch's rejection is the run's.
        let Err(AppError { message: text, .. }) = failed else {
            panic!("the run does not reject");
        };
        assert!(text.contains("message is too long"), "{text}");
        let session = h.deps.seen.session.borrow().clone().unwrap();
        let session = session.borrow();
        let at = session
            .messages
            .iter()
            .position(|m| role(m) == "assistant")
            .unwrap();
        let calls = stringify(session.messages[at].get("tool_calls").unwrap()).unwrap();
        assert!(calls.find("tc-w").unwrap() < calls.find("tc-1").unwrap());
        let blocks = session.messages[at + 1]
            .get("content")
            .and_then(Value::as_array)
            .unwrap();
        assert_eq!(blocks.len(), 2);
        let field = |i: usize, key: &str| blocks[i].as_object().and_then(|o| o.get(key)).cloned();
        assert_eq!(field(0, "tool_use_id"), Some(Value::from("tc-w")));
        assert_eq!(
            field(0, "content"),
            Some(Value::from(
                phase_write_refusal(AgentPhase::Planning).as_str()
            ))
        );
        assert_eq!(field(0, "is_error"), Some(Value::Bool(true)));
        assert_eq!(field(1, "tool_use_id"), Some(Value::from("tc-1")));
        assert!(text_of(field(1, "content").as_ref()).contains("message is too long"));
        assert_eq!(field(1, "is_error"), Some(Value::Bool(true)));
    });
}
