//! The Rust half of `W7-ENG2/run.ts`: whole runs of the real runner over the real engine port,
//! with a scripted model stream and stand-in shell collaborators. The handlers' collaborators are
//! those of W7-TURN2's replay. A world's `x` arms what the plain worlds leave out (`extras`).
#![allow(dead_code, clippy::unwrap_used, clippy::too_many_lines)]

#[path = "../common_eng2/mod.rs"]
pub mod common_eng2;
#[path = "../../../sb-turn/tests/common_w7t2/mod.rs"]
pub mod common_w7t2;
mod extras;
#[path = "../../../sb-session/tests/mock_memory/mod.rs"]
mod mock_memory;
mod taught;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use common_eng2::{array, flag, get, items, js_text, num, number, object, some, strings, text};
use common_w7t2::{Trace, World, provider_of, start_logger};
use hashlink::LinkedHashMap;
use sb_config::config::config_types::ConsensusMode;
use sb_config::config::config_types::types::tasks::{
    EscalationPolicy, InteractionConfig, InteractionMode, TaskConfig,
};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agent_core::routing::routing_types::{
    ConsensusResult, ConsensusStrategy, ExecutionTrace, PhaseOutcome, TaskClassification,
    TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState};
use sb_contracts::agents::providers::provider_core_interface::{
    ProviderCapabilities, ProviderResponse, ProviderServedBy, StopReason, TokenUsage, ToolCall,
    ToolDefinition, ToolResult,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::rag::traits::IEmbeddingProvider;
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
    AutonomyCheck, ProactiveDecomposition, ReactiveDecomposition, ReflectionDeps, TaskContextView,
};
use sb_engine::agent_core::engine::render::{ProfileStore, RenderDeps};
use sb_engine::agent_core::engine::review::{EngineClassifier, ReviewDeps};
use sb_engine::agent_core::engine::setup::{
    LoopThresholds, SessionInstinctIds, SetupDeps, SetupProfileStore, VaultList,
};
use sb_engine::agent_core::engine::synthesis::{EngineProviderManager, SynthesisDeps};
use sb_engine::agent_core::engine::tool_turn::{PlainLoopStep, ToolTurnDeps};
use sb_engine::agent_core::runner::agent_runner::{AgentRunResult, AgentRunner};
use sb_engine::agent_core::runner::orchestrator_port::*;
use sb_engine::agent_core::runner::v2_agent_runner::{V2AgentRunner, V2RunnerDeps};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_kernel::agent_core::control::control_plane::{ControlPlaneDeps, create_control_plane};
use sb_kernel::agent_core::model::model_gateway::{ModelGateway, SilentStreamPort};
use sb_kernel::agent_core::routing::confidence_estimator::EstimateContext;
use sb_kernel::agent_core::routing::consensus_manager::VerifyParams;
use sb_kernel::agent_core::runner::agent_runner::{AgentRunRequest, IOStrategy, RunnerMode};
use sb_learning::agents::instinct_retriever::InstinctRetriever;
use sb_prompt::agents::orchestrator_context_builder::collaborators::ContextBuilderDeps;
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_knowledge::ModelIntelligenceLookup;
use sb_providers::agents::providers::selection::model_chooser::{ModelPick, SeatModel};
use sb_providers::agents::providers::selection::model_selector::{
    ActiveInfo, AvailableProvider, PickedProviders,
};
use sb_providers::agents::providers::selection::task_aware_provider::TaskAwareOptions;
use sb_replay::{Outcome, assert_replay};
use sb_rt::agent_core::control::clock::{Clock, FakeClock};
use sb_rt::{AbortController, AbortReason, AbortSignal, Thrown};
use sb_session::agents::message::{Message, message};
use sb_session::agents::orchestrator_session_manager::{
    InteractionPolicy, Session, SessionManager, SessionManagerDeps, SessionRef,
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
    RoutingProviders, SupervisorExecutionStrategy, SupervisorRoutingContext, TaskClassifying,
};
use sb_turn::agents::orchestrator_write_gate::ChatWork;
use sb_values::agents::resilience_messages::MessageKey;
use sb_verify::agents::autonomy::interaction_policy::InteractionGateState;
use sb_verify::agents::autonomy::verifier_pipeline::reset_no_work_evidence_gates;
use sb_verify::agents::autonomy::verifier_pipeline_unverifiable::reset_unverifiable_state;

const TOOLS: [&str; 4] = ["file_read", "file_write", "dotnet_build", "shell_exec"];
const PROJECT: &str = "/projects/eng2";

fn s(v: &str) -> Value {
    Value::String(v.into())
}

fn js(v: &JsString) -> Value {
    Value::String(v.clone())
}

fn mode_name(
    mode: sb_turn::agents::orchestrator_intervention_pipeline::ToolExecutionMode,
) -> Value {
    use sb_turn::agents::orchestrator_intervention_pipeline::ToolExecutionMode as Mode;
    s(match mode {
        Mode::Interactive => "interactive",
        Mode::Background => "background",
        Mode::Delegated => "delegated",
    })
}

/// `JSON.stringify`; the recorder writes infinity as "inf".
fn json(v: &Value) -> String {
    stringify(v).unwrap()
}

fn limit(n: f64) -> Value {
    if n == f64::INFINITY { s("inf") } else { num(n) }
}

fn maybe(v: Option<&str>) -> Value {
    v.map_or(Value::Null, s)
}

/// FNV-1a over UTF-16 units.
fn fnv(text: &JsString) -> Value {
    let mut h: u32 = 0x811c_9dc5;
    for unit in text.units() {
        h = (h ^ u32::from(*unit)).wrapping_mul(0x0100_0193);
    }
    Value::Number(f64::from(h))
}

fn task() -> TaskClassification {
    TaskClassification {
        r#type: TaskType::CodeGeneration,
        complexity: TaskComplexity::Moderate,
        criticality: TaskCriticality::Medium,
    }
}

fn messages(list: &[Message]) -> Value {
    array(list.iter().map(|m| Value::Object((**m).clone())).collect())
}

/// Everything the engine's own stand-ins share.
struct Env {
    /// Whether the count has restarted after the acknowledgement.
    acked: Cell<bool>,
    /// Whether the last call built a pinned provider.
    pinning: Cell<bool>,
    /// When the last call came, in real time.
    heard: Cell<Instant>,
    spec: Value,
    /// The session the model was last called over.
    seen: RefCell<Option<SessionRef>>,
    trace: Rc<Trace>,
    failures: Cell<f64>,
}

impl Env {
    /// The world's `x`, for a check world only.
    fn x(&self) -> Option<&Value> {
        some(&self.spec, "x")
    }
    /// `x`, or an object without a member.
    fn armed(&self) -> &Value {
        const NONE: &Value = &Value::Null;
        self.x().unwrap_or(NONE)
    }
    /// A line only the check worlds record.
    fn more(&self, name: &str, value: impl FnOnce() -> Value) {
        if self.x().is_some() {
            self.push(&format!("{name} more"), value());
        }
    }
    fn push(&self, name: &str, value: Value) {
        const AFTER_ACK: [&str; 6] = [
            "budgetCheckpoint",
            "aware",
            "messageKey",
            "endTask",
            "settleResponse",
            "clearCredits",
        ];
        // The turns of the pin's dynamic import are the module loader's.
        if self.pinning.replace(matches!(name, "primary" | "picked")) {
            self.trace.ticks.set(0);
        }
        if !self.acked.get() && AFTER_ACK.contains(&name) {
            self.acked.set(true);
            self.trace.ticks.set(0);
        }
        self.heard.set(Instant::now());
        self.trace.push(&format!("{name} {}", json(&value)));
    }
    fn thrown(&self, who: &str) -> Result<(), AppError> {
        if text(&self.spec, "fail").as_deref() != Some(who) {
            return Ok(());
        }
        self.failures.set(self.failures.get() + 1.0);
        if self.failures.get() > number(&self.spec, "failAt").unwrap_or(0.0) {
            return Err(AppError::new(format!("{who} broke")));
        }
        Ok(())
    }
}

struct Channel(Rc<Env>);

#[async_trait::async_trait(?Send)]
impl IChannelSender for Channel {
    async fn send_text(&self, _chat: &str, _body: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    async fn send_markdown(
        &self,
        chat: &str,
        body: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.0.push("send", array(vec![s(chat), js(body)]));
        self.0.thrown("send")
    }
}

struct Gate;
impl InteractionPolicy for Gate {
    fn get(&self, _chat: &str) -> Option<InteractionGateState> {
        None
    }
}

struct Router(Rc<Env>);
impl PhaseRecorder for Router {
    fn record_execution_trace(&self, r: ExecutionTrace) -> Result<(), AppError> {
        self.0.push(
            "routerTrace",
            array(vec![
                s(&r.provider),
                s(r.role.as_str()),
                s(r.phase.as_str()),
                s(r.source.as_str()),
            ]),
        );
        self.0.thrown("routerTrace")
    }
    fn record_phase_outcome(&self, r: PhaseOutcome) -> Result<(), AppError> {
        self.0.push(
            "router",
            array(vec![
                s(&r.provider),
                s(r.role.as_str()),
                s(r.phase.as_str()),
                s(r.source.as_str()),
                s(r.status.as_str()),
                js(&r.reason),
            ]),
        );
        self.0.thrown("router")
    }
}

struct Metrics(Rc<Env>);
impl MetricsRecording for Metrics {
    fn start_task(
        &self,
        t: sb_records::metrics::metrics_recorder::TaskStart,
    ) -> Result<String, AppError> {
        self.0.push(
            "startTask",
            array(vec![s(&t.session_id), s(t.task_type.as_str())]),
        );
        self.0.more("startTask", || {
            array(vec![
                js(&t.task_description),
                maybe(t.parent_task_id.as_deref()),
                array(t.instinct_ids.iter().flatten().map(|i| s(i)).collect()),
            ])
        });
        Ok("metric-1".to_owned())
    }
    fn end_task(
        &self,
        id: &str,
        r: sb_records::metrics::metrics_recorder::TaskEnd,
    ) -> Result<(), AppError> {
        let flag = |b: Option<bool>| b.map_or(Value::Null, Value::Bool);
        self.0.push(
            "endTask",
            array(vec![
                s(id),
                s(r.agent_phase.as_str()),
                num(r.iterations),
                num(r.tool_call_count),
                flag(r.hit_max_iterations),
                flag(r.terminated_by_iteration_budget),
            ]),
        );
        self.0.thrown("endTask")
    }
}

struct Providers {
    env: Rc<Env>,
    provider: Rc<dyn IAIProvider>,
}
impl PickedProviders for Providers {
    fn can_build_picked(&self) -> bool {
        self.env.x().is_some()
    }
    fn build_picked_provider(
        &self,
        pick: &ModelPick,
        baseline: &SeatModel,
        order: Option<&[String]>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(extras::picked(
            &self.env,
            &self.provider,
            pick,
            baseline,
            order,
        ))
    }
    fn get_active_info(&self, _key: &str) -> Result<Option<ActiveInfo>, AppError> {
        if flag(self.env.armed(), "noActive") {
            return Ok(None);
        }
        Ok(Some(ActiveInfo {
            provider_name: Some("scripted".to_owned()),
            model: Some("m-1".to_owned()),
            selection_mode: None,
        }))
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        let names = match get(&self.env.spec, "providers") {
            Some(_) => strings(&self.env.spec, "providers"),
            None => vec!["a".to_owned(), "b".to_owned()],
        };
        Ok(names
            .into_iter()
            .map(|name| AvailableProvider {
                name,
                default_model: None,
            })
            .collect())
    }
}
impl RoutingProviders for Providers {
    fn get_provider(&self, _key: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(Rc::clone(&self.provider))
    }
    fn get_primary_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        extras::primary(&self.env, &self.provider, name, model)
    }
    fn get_provider_capabilities(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<ProviderCapabilities>, AppError> {
        Ok(extras::capabilities(&self.env, name, model))
    }
}
impl EngineProviderManager for Providers {}

/// The routing context's manager, which only hands the provider out.
struct Bare(Rc<dyn IAIProvider>);
impl PickedProviders for Bare {}
impl RoutingProviders for Bare {
    fn get_provider(&self, _key: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(Rc::clone(&self.0))
    }
}

struct Fixed;
impl TaskClassifying for Fixed {
    fn classify(&self, _prompt: &str) -> TaskClassification {
        task()
    }
}
impl EngineClassifier for Fixed {
    fn classify(&self, _prompt: &str) -> TaskClassification {
        task()
    }
    fn classify_tool_call(&self, _tool: &str) -> TaskClassification {
        task()
    }
}

struct Monitor(Rc<Env>);
impl Monitor {
    fn note(&self, what: &str, values: Vec<Value>) {
        self.0.push(&format!("monitor {what}"), array(values));
    }
}
impl MonitorSink for Monitor {
    fn request_start(
        &self,
        scope: String,
        message: sb_js::JsString,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.note(
            "requestStart",
            vec![s(&scope), Value::String(message), maybe(monitor.as_deref())],
        );
        Ok(())
    }
    fn join_episode(
        &self,
        scope: String,
        message: sb_js::JsString,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.note(
            "join",
            vec![s(&scope), Value::String(message), maybe(monitor.as_deref())],
        );
        Ok(())
    }
    fn goal_decomposed(
        &self,
        _scope: String,
        _tree: sb_contracts::goals::types::GoalTree,
        _monitor: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn goal_restructured(
        &self,
        _scope: String,
        _tree: sb_contracts::goals::types::GoalTree,
        _monitor: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn request_end(
        &self,
        scope: String,
        failed: Option<bool>,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        let failed = failed.map_or(Value::Null, Value::Bool);
        self.note(
            "requestEnd",
            vec![s(&scope), failed, maybe(monitor.as_deref())],
        );
        Ok(())
    }
    fn join_episode_end(
        &self,
        scope: String,
        failed: Option<bool>,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        let failed = failed.map_or(Value::Null, Value::Bool);
        self.note(
            "joinEnd",
            vec![s(&scope), failed, maybe(monitor.as_deref())],
        );
        self.0.thrown("joinEnd")
    }
    fn step_batch(
        &self,
        scope: String,
        index: f64,
        label: String,
        monitor: Option<String>,
        prior: Option<bool>,
    ) -> Result<(), AppError> {
        self.note(
            "step",
            vec![
                s(&scope),
                num(index),
                s(&label),
                maybe(monitor.as_deref()),
                prior.map_or(Value::Null, Value::Bool),
            ],
        );
        Ok(())
    }
}

struct Review(Rc<Env>);
impl Consulting for Review {
    fn should_consult(&self, _c: f64, _t: TaskClassification, _n: f64) -> ConsensusStrategy {
        self.0.trace.push("shouldConsult");
        ConsensusStrategy::Review
    }
    fn verify(self: Rc<Self>, _params: VerifyParams) -> LocalFuture<'static, ConsensusResult> {
        self.0.trace.push("verify");
        let spec = some(&self.0.spec, "consensus").unwrap();
        let result = ConsensusResult {
            agreed: flag(spec, "agreed"),
            strategy: ConsensusStrategy::Review,
            original_provider: "scripted".to_owned(),
            review_provider: None,
            reasoning: js_text(spec, "reasoning"),
            usages: None,
            unanswered: None,
        };
        Box::pin(std::future::ready(result))
    }
}

struct Half;
impl Estimating for Half {
    fn estimate(&self, _context: &EstimateContext<'_>) -> f64 {
        0.5
    }
}

struct RunDeps {
    env: Rc<Env>,
    world: Rc<World>,
    provider: Rc<dyn IAIProvider>,
    manager: Rc<SessionManager>,
    scope: RefCell<Option<TaskExecutionContext>>,
    instincts: SessionInstinctIds,
    tool_turns: Cell<usize>,
    gateway: RefCell<Option<Rc<ModelGateway>>>,
    chat_work: ChatWork,
    health: ProviderHealthRegistry,
    profiles: Option<Rc<extras::Profiles>>,
    taught: Option<taught::Taught>,
}

impl RoutingContextSource for RunDeps {
    fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext {
        SupervisorRoutingContext {
            provider_manager: Rc::new(Bare(Rc::clone(&self.provider))),
            provider_router: None,
            model_intelligence: None,
            metrics: None,
            rate_limiter: None,
            task_classifier: Rc::new(Fixed),
            health: self.provider_health(),
        }
    }
}

impl AccountingDeps for RunDeps {
    fn resolve_task_run_id(&self, _chat: Option<&str>, explicit: Option<&str>) -> Option<String> {
        Some(explicit.unwrap_or("run-1").to_owned())
    }
    fn provider_router(&self) -> Option<Rc<dyn PhaseRecorder>> {
        Some(Rc::new(Router(Rc::clone(&self.env))))
    }
    fn metrics_recorder(&self) -> Option<Rc<dyn MetricsRecording>> {
        (!flag(&self.env.spec, "noMetrics"))
            .then(|| Rc::new(Metrics(Rc::clone(&self.env))) as Rc<dyn MetricsRecording>)
    }
    fn metrics(&self) -> Option<Rc<dyn UsageMetrics>> {
        None
    }
    fn rate_limiter(&self) -> Option<Rc<dyn UsageRateLimiter>> {
        None
    }
}

impl SynthesisDeps for RunDeps {
    fn provider_manager(&self) -> Rc<dyn EngineProviderManager> {
        Rc::new(Providers {
            env: Rc::clone(&self.env),
            provider: Rc::clone(&self.provider),
        })
    }
}

impl ReviewDeps for RunDeps {
    fn system_prompt(&self) -> JsString {
        "SYSTEM".into()
    }
    fn task_classifier(&self) -> Rc<dyn EngineClassifier> {
        Rc::new(Fixed)
    }
}

impl RenderDeps for RunDeps {
    fn budget_deps(&self) -> BudgetDeps {
        let iterations = number(&self.env.spec, "limit").unwrap();
        BudgetDeps {
            unified_budget_manager: extras::dollars(&self.env),
            task_config: TaskConfig {
                concurrency_limit: 1.0,
                message_burst_window_ms: 0.0,
                message_burst_max_messages: 1.0,
                interactive_max_iterations: iterations,
                interactive_token_budget: number(&self.env.spec, "budget").unwrap_or(-1.0),
                background_epoch_max_iterations: iterations,
                background_auto_continue: flag(self.env.armed(), "continues"),
                interactive_auto_continue: flag(self.env.armed(), "continues"),
                background_max_epochs: number(self.env.armed(), "epochs").unwrap_or(1.0),
            },
            max_iterations: number(self.env.armed(), "maxIterations"),
            stream_initial_timeout_ms: 600_000.0,
            stream_stall_timeout_ms: 300_000.0,
        }
    }
    fn session_manager(&self) -> Rc<SessionManager> {
        Rc::clone(&self.manager)
    }
    fn user_profile_store(&self) -> Option<Rc<dyn ProfileStore>> {
        let store = self.profiles.clone()?;
        Some(store)
    }
    fn default_language(&self) -> String {
        text(self.env.armed(), "language").unwrap_or_else(|| "en".to_owned())
    }
}

impl ReflectionDeps for RunDeps {
    fn progress_assessment_enabled(&self) -> bool {
        false
    }
    fn task_manager(&self) -> Option<Rc<dyn TaskControl>> {
        flag(self.env.armed(), "tasks").then(|| Rc::new(extras::Tasks) as Rc<dyn TaskControl>)
    }
    fn dm_policy(&self) -> Option<Rc<dyn AutonomyCheck>> {
        some(self.env.armed(), "dm")
            .map(|_| Rc::new(extras::Policy(Rc::clone(&self.env))) as Rc<dyn AutonomyCheck>)
    }
    fn get_task_execution_context(&self) -> Option<TaskContextView> {
        self.scope.borrow().as_ref().map(|c| TaskContextView {
            identity_key: Some(c.identity_key.clone()),
            task_run_id: Some(c.task_run_id.clone()),
        })
    }
    fn require_plan_review(
        &self,
        chat_id: &str,
        reason: &str,
        plan_text: &JsString,
        requested_by: &str,
    ) -> Result<(), AppError> {
        self.env.push(
            "requirePlanReview",
            array(vec![s(chat_id), s(reason), js(plan_text), s(requested_by)]),
        );
        self.env.thrown("gate")
    }
    fn build_intervention_deps(
        &self,
        system_prompt: Rc<dyn Fn() -> JsString>,
    ) -> Result<Rc<dyn InterventionDeps>, AppError> {
        self.env.push("buildInterventionDeps", js(&system_prompt()));
        Ok(Rc::clone(&self.world) as Rc<dyn InterventionDeps>)
    }
    fn build_structured_progress_signal(
        &self,
        _prompt: &JsString,
        _title: &JsString,
        mut signal: TaskProgressSignal,
        _language: Option<ProgressLanguage>,
    ) -> Result<TaskProgressSignal, AppError> {
        let mut summary: Vec<u16> = "s:".encode_utf16().collect();
        summary.extend_from_slice(signal.message.units());
        signal.user_summary = Some(JsString::from_units(summary));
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
        self.env.push(
            "proactive",
            array(vec![
                s(&o.conversation_scope),
                js(&o.user_message),
                s(&o.chat_id),
                s(o.agent_state.phase.as_str()),
            ]),
        );
        let thrown = self.env.thrown("proactive");
        let mut state = o.agent_state;
        if flag(&self.env.spec, "decomposed") {
            state.phase = AgentPhase::Executing;
        }
        Box::pin(std::future::ready(thrown.map(|()| state)))
    }
    fn run_reactive_goal_decomposition(
        &self,
        o: ReactiveDecomposition,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.env.push(
            "reactive",
            array(vec![
                s(&o.conversation_scope),
                s(&o.chat_id),
                js(&o.response_text),
            ]),
        );
        Box::pin(std::future::ready(Ok(())))
    }
    fn chat_work(&self) -> ChatWork {
        Rc::clone(&self.chat_work)
    }
}

impl SetupDeps for RunDeps {
    fn provider_health(&self) -> ProviderHealthRegistry {
        self.health.clone()
    }
    fn setup_profile_store(&self) -> Option<Rc<dyn SetupProfileStore>> {
        let store = self.profiles.clone()?;
        Some(store)
    }
    fn vault_registry(&self) -> Option<VaultList> {
        extras::vaults(&self.env)
    }
    fn embedding_provider(&self) -> Option<Rc<dyn IEmbeddingProvider>> {
        some(self.env.armed(), "embed")
            .map(|_| Rc::new(extras::Embedder(Rc::clone(&self.env))) as Rc<dyn IEmbeddingProvider>)
    }
    fn model_intelligence(&self) -> Option<Rc<dyn ModelIntelligenceLookup>> {
        number(self.env.armed(), "known").map(|_| {
            Rc::new(extras::Known(Rc::clone(&self.env))) as Rc<dyn ModelIntelligenceLookup>
        })
    }
    fn conformance_enabled(&self) -> Option<bool> {
        get(self.env.armed(), "conformance").and_then(Value::as_bool)
    }
    fn conformance_framework_paths_only(&self) -> Option<bool> {
        get(self.env.armed(), "frameworkOnly").and_then(Value::as_bool)
    }
    fn loop_thresholds(&self) -> LoopThresholds {
        extras::thresholds(&self.env)
    }
    fn note_guidance_shown(
        &self,
        chat_id: &str,
        ids: &[String],
        run: Option<&str>,
    ) -> Result<(), AppError> {
        let ids = array(ids.iter().map(|i| s(i)).collect());
        self.env
            .push("guidance", array(vec![s(chat_id), ids, maybe(run)]));
        Ok(())
    }
    fn soul_loader(&self) -> Option<Rc<SoulLoader>> {
        self.taught.as_ref().map(|t| Rc::clone(&t.soul))
    }
    fn instinct_retriever(&self) -> Option<InstinctRetriever> {
        self.taught.as_ref()?.retriever.clone()
    }
    fn autonomous_default_enabled(&self) -> bool {
        flag(self.env.armed(), "autoDefault")
    }
    fn autonomous_default_hours(&self) -> f64 {
        number(self.env.armed(), "autoHours").unwrap_or(24.0)
    }
    fn current_session_instinct_ids(&self) -> SessionInstinctIds {
        Rc::clone(&self.instincts)
    }
    fn monitor_lifecycle(&self) -> Option<Rc<dyn MonitorSink>> {
        flag(&self.env.spec, "monitor")
            .then(|| Rc::new(Monitor(Rc::clone(&self.env))) as Rc<dyn MonitorSink>)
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
            system_prompt: "base".into(),
            task_classifier: Box::new(|_| Ok(task())),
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
        request: &AgentRunSetupInput,
        query_text: &JsString,
        supports_vision: bool,
    ) -> Result<SessionRef, AppError> {
        self.env.push(
            "freshSession",
            array(vec![
                s(request.mode.as_str()),
                js(query_text),
                Value::Bool(supports_vision),
            ]),
        );
        self.env
            .more("freshSession", || extras::request_fields(request));
        let mut messages = extras::history(&self.env);
        messages.push(message("user", js(query_text)));
        Ok(Rc::new(RefCell::new(Session {
            messages,
            visible_messages: Some(Vec::new()),
            ..Session::default()
        })))
    }
    fn build_fixed_supervisor_execution_strategy(
        &self,
        prompt: &JsString,
        identity_key: &str,
        provider_name: &str,
        model_id: Option<&str>,
        provider: Rc<dyn IAIProvider>,
    ) -> Result<SupervisorExecutionStrategy, AppError> {
        extras::fixed_strategy(
            &self.env,
            prompt,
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
        self.env.push(
            "profile",
            array(vec![
                s(&chat_id),
                s(&identity_key),
                js(&query_text),
                maybe(user_id.as_deref()),
            ]),
        );
        self.env
            .more("profile", || array(vec![maybe(channel_type.as_deref())]));
        Box::pin(std::future::ready(self.env.thrown("profile")))
    }
    fn settle_run_response(&self, chat: &str, mode: ToolExecutionMode) -> Result<(), AppError> {
        self.env
            .push("settleResponse", array(vec![s(chat), mode_name(mode)]));
        Ok(())
    }
    fn clear_run_instinct_credits(
        &self,
        chat_id: &str,
        success: Option<bool>,
        task_run_id: Option<&str>,
    ) -> Result<(), AppError> {
        let terminal = success.map_or(Value::Null, |b| {
            object(vec![("success", Some(Value::Bool(b)))])
        });
        self.env.push(
            "clearCredits",
            array(vec![s(chat_id), terminal, maybe(task_run_id)]),
        );
        Ok(())
    }
}

impl PrepareIterationDeps for RunDeps {
    fn build_worker_tool_definitions(
        &self,
        _task: &TaskClassification,
    ) -> Result<Vec<ToolDefinition>, AppError> {
        Ok(TOOLS
            .iter()
            .map(|name| ToolDefinition {
                name: (*name).to_owned(),
                description: format!("the {name} tool"),
                input_schema: [
                    ("type", s("object")),
                    ("properties", Value::Object(Object::new())),
                ]
                .into_iter()
                .collect(),
            })
            .collect())
    }
}

impl ToolTurnDeps for RunDeps {
    fn consensus_manager(&self) -> Option<Rc<dyn Consulting>> {
        some(&self.env.spec, "consensus")
            .map(|_| Rc::new(Review(Rc::clone(&self.env))) as Rc<dyn Consulting>)
    }
    fn consensus_mode(&self) -> ConsensusMode {
        ConsensusMode::Always
    }
    fn confidence_estimator(&self) -> Option<Rc<dyn Estimating>> {
        some(&self.env.spec, "consensus").map(|_| Rc::new(Half) as Rc<dyn Estimating>)
    }
    fn execute_tool_calls(
        &self,
        chat_id: String,
        calls: Vec<ToolCall>,
        options: ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>> {
        let turns = items(&self.env.spec, "turnResults");
        let index = self.tool_turns.get();
        self.tool_turns.set(index + 1);
        let turn = turns[index.min(turns.len() - 1)].clone();
        let made = array(
            calls
                .iter()
                .map(|c| {
                    object(vec![
                        ("id", Some(c.id.clone())),
                        ("name", Some(s(&c.name))),
                        ("input", Some(c.input.clone())),
                    ])
                })
                .collect(),
        );
        self.env.push(
            "execute",
            array(vec![
                s(&chat_id),
                made,
                options.mode.map_or(Value::Null, mode_name),
                maybe(options.user_id.as_deref()),
                maybe(options.identity_key.as_deref()),
                options.task_prompt.as_ref().map_or(Value::Null, js),
                options
                    .session_messages
                    .as_ref()
                    .map_or(Value::Null, |m| num(m.borrow().messages.len() as f64)),
                options
                    .agent_state
                    .as_ref()
                    .map_or(Value::Null, |a| s(a.phase.as_str())),
                options
                    .touched_files
                    .as_ref()
                    .map_or(Value::Null, |f| array(f.iter().map(|p| s(p)).collect())),
            ]),
        );
        self.env
            .more("execute", || extras::execute_fields(&options));
        if let Err(error) = self.env.thrown("execute") {
            return Box::pin(std::future::ready(Err(error)));
        }
        let content = items(&turn, "content");
        let errors = items(&turn, "errors");
        let results = calls
            .iter()
            .enumerate()
            .map(|(i, c)| ToolResult {
                tool_call_id: c.id.clone(),
                content: content
                    .get(i)
                    .and_then(Value::as_str)
                    .cloned()
                    .unwrap_or_else(|| format!("{} done", c.name).as_str().into()),
                is_error: Some(errors.get(i).and_then(Value::as_bool).unwrap_or(false)),
                metadata: None,
            })
            .collect();
        Box::pin(std::future::ready(Ok(results)))
    }
    fn emit_tool_result(
        &self,
        chat_id: &str,
        call: &ToolCall,
        result: &ToolResult,
        _signature: Option<&sb_contracts::learning::error_signature::ErrorSignature>,
    ) -> Result<(), AppError> {
        self.env.push(
            "emit",
            array(vec![
                s(chat_id),
                call.id.clone(),
                result.is_error.map_or(Value::Null, Value::Bool),
            ]),
        );
        Ok(())
    }
    fn build_tool_batch_progress_signal(
        &self,
        prompt: &JsString,
        title: &JsString,
        calls: &[ToolCall],
        language: ProgressLanguage,
    ) -> Result<TaskProgressSignal, AppError> {
        self.env.push(
            "progress",
            array(vec![
                js(prompt),
                js(title),
                num(calls.len() as f64),
                s(extras::language(language)),
            ]),
        );
        self.env.thrown("progress")?;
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
    fn emit_plain_loop_step(&self, step: PlainLoopStep) -> Result<(), AppError> {
        self.env.push(
            "plainStep",
            array(vec![
                s(&step.conversation_scope),
                num(step.batch_index),
                s(&step.tool_label),
                Value::Bool(step.prior_batch_failed),
            ]),
        );
        self.env.thrown("plainStep")
    }
}

impl PortDeps for RunDeps {
    fn settle_goal_tree(&self, scope: &str, status: TerminalStatus) -> Result<(), AppError> {
        self.env
            .push("settleTree", array(vec![s(scope), s(status.as_str())]));
        Ok(())
    }
    fn build_task_aware_provider(
        &self,
        name: &str,
        _task: &TaskClassification,
        phase: AgentPhase,
        _options: TaskAwareOptions,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        self.env
            .push("aware", array(vec![s(name), s(phase.as_str())]));
        Ok(None)
    }
    fn maybe_compact_session(
        &self,
        _session: &SessionRef,
        name: &str,
        model: Option<&str>,
        system: &JsString,
        chars: f64,
    ) -> Result<(), AppError> {
        self.env.push(
            "compact",
            array(vec![s(name), maybe(model), fnv(system), num(chars)]),
        );
        Ok(())
    }
    fn save_budget_exceeded_checkpoint(
        &self,
        p: BudgetCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.env.push(
            "budgetCheckpoint",
            array(vec![s(&p.task_id), limit(p.used), limit(p.budget)]),
        );
        Box::pin(std::future::ready(Ok(())))
    }
    fn save_rolling_checkpoint(
        &self,
        p: EpochCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.env.push(
            "rollingCheckpoint",
            array(vec![s(&p.task_id), num(p.epoch)]),
        );
        Box::pin(std::future::ready(Ok(())))
    }
    fn clear_run_checkpoint(
        &self,
        task_id: String,
    ) -> Option<LocalFuture<'static, Result<(), AppError>>> {
        if flag(&self.env.spec, "noClear") {
            return None;
        }
        self.env.trace.push(&format!("clearCheckpoint {task_id}"));
        Some(Box::pin(std::future::ready(self.env.thrown("clear"))))
    }
    fn with_task_execution_context(
        &self,
        context: TaskExecutionContext,
        run: LocalFuture<'static, Result<AgentRunResult, AppError>>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>> {
        self.env.push(
            "scope",
            array(vec![
                s(&context.chat_id),
                maybe(context.user_id.as_deref()),
                s(&context.identity_key),
                s(&context.task_run_id),
                context.delegated.map_or(Value::Null, Value::Bool),
            ]),
        );
        self.env.more("scope", || {
            array(vec![maybe(context.conversation_id.as_deref())])
        });
        *self.scope.borrow_mut() = Some(context);
        // `return await run()` of an `async` function.
        Box::pin(async move { sb_rt::start(run).await })
    }
    fn port_on_epoch_rollover(
        &self,
        continued: bool,
        epoch: f64,
        _state: &AgentState,
        ctx: &EngineRunContext,
    ) -> Result<(), AppError> {
        self.env
            .push("rollover", array(vec![Value::Bool(continued), num(epoch)]));
        if self.env.x().is_some() {
            self.env.push("context", extras::context_fields(ctx));
        }
        Ok(())
    }
    fn record_in_run_trajectory_credit(&self, c: TrajectoryCredit) -> Result<(), AppError> {
        self.env.push(
            "credit",
            array(vec![
                s(&c.chat_id),
                js(&c.task_description),
                Value::Bool(c.success),
                num(c.step_results.len() as f64),
            ]),
        );
        self.env.thrown("credit")
    }
    fn map_terminal_reason_to_message_key(
        &self,
        reason: Option<&str>,
        status: TerminalStatus,
    ) -> Option<MessageKey> {
        self.env
            .push("messageKey", array(vec![maybe(reason), s(status.as_str())]));
        some(&self.env.spec, "messageKey").map(|_| MessageKey::ProviderFailing)
    }
    fn create_gateway(&self) -> Rc<ModelGateway> {
        Rc::clone(self.gateway.borrow().as_ref().unwrap())
    }
    fn random_uuid(&self) -> String {
        self.world.random_uuid()
    }
    fn phase_refuses(&self, name: &str, phase: AgentPhase) -> bool {
        self.env
            .push("phaseRefuses", array(vec![s(name), s(phase.as_str())]));
        text(&self.env.spec, "refuse").is_some_and(|r| r == name)
    }
}

/// The scripted model stream.
fn stream(env: Rc<Env>) -> SilentStreamPort {
    let turns = Cell::new(0_usize);
    Rc::new(move |args| {
        let all = items(&env.spec, "turns");
        let turn = all[turns.get().min(all.len() - 1)].clone();
        turns.set(turns.get() + 1);
        let session: SessionRef = Rc::clone(&args.session)
            .downcast::<RefCell<Session>>()
            .unwrap();
        *env.seen.borrow_mut() = Some(session.clone());
        {
            let session = session.borrow();
            let list = messages(&session.messages);
            env.push(
                "stream",
                array(vec![
                    fnv(&args.system_prompt),
                    fnv(&args.turn_context.clone().unwrap_or_default()),
                    num(session.messages.len() as f64),
                    fnv(&JsString::from(json(&list).as_str())),
                    array(args.tool_definitions.iter().map(|t| s(&t.name)).collect()),
                ]),
            );
            // `JSON.stringify(undefined)` in a template.
            match session.messages.last() {
                Some(m) => env.push("last", Value::Object((**m).clone())),
                None => env.trace.push("last undefined"),
            }
        }
        let result = match text(&turn, "throws") {
            Some(message) => Err(AppError::new(message)),
            None => {
                let calls: Vec<ToolCall> = items(&turn, "calls")
                    .iter()
                    .map(|c| ToolCall {
                        id: c.get("id").cloned().unwrap_or(Value::Undefined),
                        name: text(c, "name").unwrap().into(),
                        input: c.get("input").cloned().unwrap_or(Value::Undefined),
                        provider_metadata: None,
                    })
                    .collect();
                let output = number(&turn, "output").unwrap_or(5.0);
                Ok(ProviderResponse {
                    text: js_text(&turn, "text").unwrap_or_default(),
                    stop_reason: if calls.is_empty() {
                        StopReason::EndTurn
                    } else {
                        StopReason::ToolUse
                    },
                    tool_calls: calls,
                    usage: Some(TokenUsage {
                        input_tokens: 7.0,
                        output_tokens: output,
                        total_tokens: 7.0 + output,
                        cache_read_input_tokens: number(&turn, "cached"),
                        ..TokenUsage::default()
                    }),
                    served_by: some(&turn, "served").map(|v| ProviderServedBy {
                        provider: text(v, "provider").unwrap(),
                        model: text(v, "model"),
                    }),
                    meta: None,
                    auxiliary_usage: None,
                })
            }
        };
        sb_rt::start(async move { result })
    })
}

struct Io {
    mode: RunnerMode,
    signal: AbortSignal,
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
        self.signal.clone()
    }
}

fn result_value(r: &AgentRunResult) -> Value {
    let state = r.terminal_state.as_ref().unwrap();
    let trace = r
        .tool_trace
        .iter()
        .map(|t| {
            object(vec![
                ("toolName", Some(s(&t.tool_name))),
                ("toolCallId", t.tool_call_id.clone()),
                ("success", Some(Value::Bool(t.success))),
                ("summary", Some(js(&t.summary))),
                ("args", t.args.as_ref().map(js)),
                ("timestamp", Some(num(t.timestamp))),
            ])
        })
        .collect();
    array(vec![
        s(r.status.as_str()),
        js(&r.final_text),
        js(&r.final_summary),
        maybe(r.reason.as_deref()),
        s(&r.provider),
        maybe(r.model.as_deref()),
        s(&r.catalog_version),
        num(r.assignment_version),
        array(r.touched_files.iter().map(|f| s(f)).collect()),
        array(trace),
        s(state.phase.as_str()),
        num(state.iteration),
        num(state.step_results.len() as f64),
    ])
}

async fn drive(spec: Value) -> Value {
    let untimed = some(&spec, "x").is_some_and(|x| flag(x, "untimed"));
    let trace = Trace::new("<no-project>".to_owned(), "<kiln>".to_owned(), !untimed);
    // What the handlers' stand-ins read; `turnResults` is the engine's own.
    let world = World::new(spec.clone(), Rc::clone(&trace));
    let env = Rc::new(Env {
        acked: Cell::new(false),
        pinning: Cell::new(false),
        heard: Cell::new(Instant::now()),
        spec: spec.clone(),
        seen: RefCell::new(None),
        trace: Rc::clone(&trace),
        failures: Cell::new(0.0),
    });
    let manager = SessionManager::new(SessionManagerDeps {
        channel: Rc::new(Channel(Rc::clone(&env))),
        interaction_policy: Rc::new(Gate),
        active_goal_trees: Rc::default(),
        pending_resume_trees: Rc::default(),
        memory_manager: extras::memory(&env),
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
    let deps = Rc::new(RunDeps {
        env: Rc::clone(&env),
        provider: provider_of(&world),
        world,
        manager: Rc::clone(&manager),
        scope: RefCell::new(None),
        instincts: Rc::new(RefCell::new(LinkedHashMap::new())),
        tool_turns: Cell::new(0),
        gateway: RefCell::new(Some(Rc::new(ModelGateway::new(stream(Rc::clone(&env)))))),
        chat_work: Rc::new(|| Err(AppError::new("no chat work"))),
        health: extras::health(&env),
        profiles: extras::Profiles::of(&env),
        taught: taught::Taught::of(env.armed()),
    });
    extras::seed_session(&env, &manager);
    let uninstall = extras::substitute(&env);
    let core = create_agent_core_port(deps.clone()).unwrap();
    let pinned = Rc::new(FakeClock::new(1000.0));
    let clock: Rc<dyn Clock> = pinned.clone();
    let control_plane = create_control_plane(ControlPlaneDeps {
        clock: Rc::clone(&clock),
        seed: core.seed,
        create_health_core: core.create_health_core,
        learning: None,
        ring_capacity: None,
    });
    let port = core.port;
    let runner = V2AgentRunner::new(V2RunnerDeps {
        control_plane,
        gateway: core.gateway,
        port,
        clock,
    });
    let abort = AbortController::new();
    let mut request = AgentRunRequest {
        prompt: js_text(&spec, "prompt").unwrap_or_default(),
        chat_id: "chat-1".to_owned(),
        channel_type: "web".to_owned(),
        conversation_id: text(&spec, "conversationId"),
        user_id: text(&spec, "userId"),
        instinct_owner: None,
        task_run_id: text(&spec, "taskRunId"),
        attachments: None,
        user_content: None,
        assigned_provider: None,
        assigned_model: None,
        parent_metric_id: None,
        workspace_lease: None,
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
    };
    extras::fill_request(&env, &mut request);
    let mode = match text(&spec, "mode").unwrap().as_str() {
        "interactive" => RunnerMode::Interactive,
        "background" => RunnerMode::Background,
        "worker" => RunnerMode::Worker,
        _ => RunnerMode::SupervisorNode,
    };
    let io = Rc::new(Io {
        mode,
        signal: abort.signal().clone(),
    });
    if flag(&spec, "cancelled") {
        abort.abort(AbortReason::Aborted);
    }
    sb_rt::yield_now().await;
    trace.logs();
    let running = Rc::new(Cell::new(true));
    let live = Rc::clone(&running);
    let (counter, heard) = (Rc::clone(&trace), Rc::clone(&env));
    let spinner = sb_rt::start(async move {
        // As the recorder: a run that waits out a backoff sleeps on the pinned clock.
        while live.get() {
            let waits = if untimed {
                heard.heard.get().elapsed() > Duration::from_millis(200)
            } else {
                counter.ticks.get() >= 4000
            };
            if !waits {
                sb_rt::yield_now().await;
                counter.ticks.set(counter.ticks.get() + 1);
            } else {
                // No timer: it would move the pinned date, which the recorder's does not.
                sb_rt::yield_now().await;
                if live.get() {
                    pinned.advance(60_000.0);
                    heard.heard.set(Instant::now());
                    counter.ticks.set(0);
                }
            }
        }
    });
    let result = sb_rt::start(runner.run(request, io)).await;
    match &result {
        Ok(r) => trace.push(&format!("result {}", json(&result_value(r)))),
        Err(e) => trace.push(&format!("threw {}", e.message)),
    }
    running.set(false);
    spinner.await;
    trace.ticks.set(0);
    let seen = env.seen.borrow().clone();
    if let Some(session) = seen {
        let all = messages(&session.borrow().messages);
        trace.push(&format!("session {}", json(&all)));
        let visible = messages(&manager.get_visible_transcript(&session));
        trace.push(&format!("visible {}", json(&visible)));
        let snapshot = session.borrow().last_journal_snapshot.clone();
        let line = snapshot.map_or("undefined".to_owned(), |v| json(&v));
        trace.push(&format!("snapshot {line}"));
    }
    let instincts = deps
        .instincts
        .borrow()
        .iter()
        .map(|(key, ids)| array(vec![s(key), array(ids.iter().map(|i| s(i)).collect())]))
        .collect();
    trace.push(&format!("instincts {}", json(&array(instincts))));
    if let Some(uninstall) = uninstall {
        uninstall();
    }
    trace.take()
}

/// Replays one recording. The caller gives it a thread of its own: the process-wide counts and
/// warn-once lists of the recorder's process start over with each recording.
pub fn replay(path: &std::path::Path) {
    start_logger();
    replay_as_is(path);
}

/// [`replay`] with the logger as the process has it: made or not.
pub fn replay_as_is(path: &std::path::Path) {
    let report = assert_replay(path, |case| {
        reset_unverifiable_state();
        reset_no_work_evidence_gates();
        let spec = case.input.clone();
        let out = sb_rt::run(async move {
            sb_rt::use_virtual_time();
            drive(spec).await
        })
        .unwrap();
        if std::env::var_os("SB_DUMP").is_some_and(|n| n.to_str() == Some(case.name.as_str())) {
            for line in out.as_array().unwrap() {
                println!("DUMP {}", line.as_str().unwrap().to_string_lossy());
            }
        }
        Outcome::Ok(out)
    });
    println!("{}: {report}", path.display());
}
