//! The mocks of `v2-agent-runner*.test.ts`: the scripted gateway stream, the fake health core,
//! the plane over the real primitives and the orchestrator port with its spies.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::agent_core::control::budget::{Budget, ChildBudget};
use sb_contracts::agent_core::control::run_clock::RunClockView;
use sb_contracts::agent_core::events::agent_event::{AgentEvent, EmittableEvent, ProgressInput};
use sb_contracts::agent_core::routing::routing_types::{
    TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ProviderServedBy, StopReason,
    TokenUsage, ToolCall, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::supervisor::supervisor_types::{ToolTraceRow, WorkerToolTrace};
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::runner::agent_runner::{
    AgentRunRequest, AgentRunResult, AgentRunner, IOStrategy, RunnerMode,
};
use sb_engine::agent_core::runner::orchestrator_port::*;
use sb_engine::agent_core::runner::v2_agent_runner::{V2AgentRunner, V2RunnerDeps};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::control::budget::create_budget;
use sb_kernel::agent_core::control::budget_scope::{debit_run_budget, run_budget};
use sb_kernel::agent_core::control::failure_ledger::{HealthCore, create_failure_ledger};
use sb_kernel::agent_core::control::policy::{PolicySeed, RunMode, resolve_run_budget_policy};
use sb_kernel::agent_core::control::run_clock::open_run_clock;
use sb_kernel::agent_core::events::event_bus::{
    AgentRunEventBus, AgentRunEventBusOptions, create_agent_run_event_bus,
};
use sb_kernel::agent_core::model::model_gateway::{ModelGateway, SilentStreamPort};
use sb_kernel::agent_core::runner::v2_agent_runner::{ControlPlane, OpenRunResult};
use sb_kernel::agents::iteration_health_tracker::IterationHealthTracker;
use sb_rt::agent_core::control::clock::{Clock, FakeClock};
use sb_rt::{AbortController, AbortSignal, Thrown};
use sb_session::agents::orchestrator_session_manager::{Session, SessionRef};
use sb_turn::agents::orchestrator_supervisor_routing::{
    SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRole,
};
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;

pub const SEED: PolicySeed = PolicySeed {
    stream_initial_timeout_ms: 600_000.0,
    stream_stall_timeout_ms: 300_000.0,
    provider_first_response_ms: 90_000.0,
    task_inactivity_ms: 600_000.0,
    min_inactivity_over_stream_ratio: 2.0,
    output_token_cap: 100_000.0,
    cost_cap_usd: 10.0,
    task_hard_ms: None,
};

pub fn ready<T: 'static>(value: T) -> LocalFuture<'static, T> {
    Box::pin(std::future::ready(value))
}

/// Settles when the fake clock has moved `ms` on.
pub fn sleep(clock: &FakeClock, ms: f64) -> sb_rt::Task<()> {
    let timer = sb_rt::Task::pending();
    let done = timer.clone();
    clock.set_timer(ms, Box::new(move || done.settle(())));
    timer
}

// ── provider and responses ──────────────────────────────────────────────────

pub struct Provider(pub String);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Provider {
    fn name(&self) -> String {
        self.0.clone()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    fn model(&self) -> Option<String> {
        Some("mock-model".into())
    }
    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Err(AppError::new("not called"))
    }
}

pub fn usage(input: f64, output: f64) -> TokenUsage {
    TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: input + output,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
        cache_read_field: None,
    }
}

/// `mkResponse()`.
pub fn response() -> ProviderResponse {
    ProviderResponse {
        text: "ok".into(),
        tool_calls: Vec::new(),
        stop_reason: StopReason::EndTurn,
        usage: Some(usage(10.0, 5.0)),
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

pub fn say(text: &str) -> ProviderResponse {
    ProviderResponse {
        text: text.into(),
        ..response()
    }
}

pub fn tool_use(text: &str, id: &str, name: &str) -> ProviderResponse {
    ProviderResponse {
        text: text.into(),
        stop_reason: StopReason::ToolUse,
        tool_calls: vec![ToolCall {
            id: id.into(),
            name: name.into(),
            input: Value::Object(Object::new()),
            provider_metadata: None,
        }],
        ..response()
    }
}

pub type Scripted = Result<ProviderResponse, AppError>;

/// `scriptedStream`: one entry per call, the last one repeats.
pub fn scripted(script: Vec<Scripted>) -> SilentStreamPort {
    let at = Cell::new(0);
    Rc::new(move |_args| {
        let i: usize = at.replace(at.get() + 1);
        let next = script[i.min(script.len() - 1)].clone();
        sb_rt::start(std::future::ready(next))
    })
}

pub fn answers(responses: Vec<ProviderResponse>) -> SilentStreamPort {
    scripted(responses.into_iter().map(Ok).collect())
}

// ── health ──────────────────────────────────────────────────────────────────

/// The stateful fake `HealthCore`.
pub struct Health {
    pub consecutive: Cell<f64>,
    pub abort: bool,
    /// `shouldAskUser`, given the consecutive failures.
    pub ask: fn(f64) -> bool,
    pub backoff: f64,
}

impl Default for Health {
    fn default() -> Self {
        Self {
            consecutive: Cell::new(0.0),
            abort: false,
            ask: |_| false,
            backoff: 1000.0,
        }
    }
}

impl HealthCore for Health {
    fn record_success(&self) {
        self.consecutive.set(0.0);
    }
    fn record_failure(&self) {
        self.consecutive.set(self.consecutive.get() + 1.0);
    }
    fn should_abort(&self) -> bool {
        self.abort
    }
    fn should_ask_user(&self) -> bool {
        (self.ask)(self.consecutive.get())
    }
    fn backoff_ms(&self) -> f64 {
        self.backoff
    }
    fn consecutive(&self) -> f64 {
        self.consecutive.get()
    }
}

// ── the plane ───────────────────────────────────────────────────────────────

pub struct Opened {
    pub mode: RunMode,
    pub parent_clock_view: Option<Rc<dyn RunClockView>>,
    pub child_budget: Option<ChildBudget>,
    pub run: OpenRunResult,
}

/// `mkPlane`: the real clock, ledger, budget and bus; it keeps what it opened.
pub struct Plane {
    pub clock: FakeClock,
    pub health: Rc<Health>,
    pub seed: PolicySeed,
    pub opened: RefCell<Vec<Rc<Opened>>>,
    bus: RefCell<Option<Rc<dyn AgentRunEventBus>>>,
}

pub fn plane_with(health: Health, seed: PolicySeed) -> Rc<Plane> {
    Rc::new(Plane {
        clock: FakeClock::new(0.0),
        health: Rc::new(health),
        seed,
        opened: RefCell::default(),
        bus: RefCell::default(),
    })
}

pub fn plane() -> Rc<Plane> {
    plane_with(Health::default(), SEED)
}

impl Plane {
    pub fn opened(&self) -> Rc<Opened> {
        self.opened.borrow()[0].clone()
    }
    pub fn budget(&self) -> Rc<dyn Budget> {
        self.opened().run.budget.clone()
    }
    pub fn events(&self) -> Vec<Rc<AgentEvent>> {
        self.bus
            .borrow()
            .as_ref()
            .map_or_else(Vec::new, |b| b.log())
    }
    pub fn types(&self) -> Vec<&'static str> {
        self.events().iter().map(|e| e.body.event_type()).collect()
    }
    pub fn count(&self, kind: &str) -> usize {
        self.types().iter().filter(|t| **t == kind).count()
    }
    pub fn first(&self, kind: &str) -> Option<Rc<AgentEvent>> {
        self.events()
            .into_iter()
            .find(|e| e.body.event_type() == kind)
    }
    pub fn beats(&self, source: &str) -> usize {
        self.events()
            .iter()
            .filter(|e| {
                matches!(e.body, EmittableEvent::Heartbeat { source: s } if s.as_str() == source)
            })
            .count()
    }
}

impl ControlPlane for Plane {
    fn open_run(
        &self,
        mode: RunMode,
        parent_clock_view: Option<Rc<dyn RunClockView>>,
        child_budget: Option<ChildBudget>,
    ) -> OpenRunResult {
        let policy = resolve_run_budget_policy(mode, &self.seed).policy;
        let run = OpenRunResult {
            clock: open_run_clock(Rc::new(self.clock.clone()), &policy),
            ledger: create_failure_ledger(self.health.clone()),
            budget: create_budget(policy.output_token_cap, policy.cost_cap_usd, None),
        };
        let handed = OpenRunResult {
            clock: run.clock.clone(),
            ledger: run.ledger.clone(),
            budget: run.budget.clone(),
        };
        self.opened.borrow_mut().push(Rc::new(Opened {
            mode,
            parent_clock_view,
            child_budget,
            run,
        }));
        handed
    }

    fn open_bus(
        &self,
        run_id: &str,
        _io: Rc<dyn IOStrategy>,
        _parent_run_id: Option<&str>,
    ) -> Rc<dyn AgentRunEventBus> {
        let bus = create_agent_run_event_bus(AgentRunEventBusOptions {
            run_id: run_id.to_owned(),
            parent_run_id: None,
            clock: Rc::new(self.clock.clone()),
            ring_capacity: None,
        });
        *self.bus.borrow_mut() = Some(bus.clone());
        bus
    }
}

// ── the port ────────────────────────────────────────────────────────────────

type ToolHook =
    Box<dyn Fn(ExecuteToolCallsParams) -> LocalFuture<'static, Result<ToolTurnResult, AppError>>>;
type Hook = Box<dyn Fn()>;
type AsyncHook = Box<dyn Fn() -> LocalFuture<'static, ()>>;

#[derive(Clone)]
pub struct Recorded {
    pub provider: String,
    pub usage: Option<TokenUsage>,
    pub model: Option<String>,
}

/// `mkPort`: the options are the public fields, the spies the records.
pub struct Port {
    pub provider: Rc<dyn IAIProvider>,
    pub reflection: Option<ReflectionDispatchResult>,
    pub decision: ReflectionDecision,
    /// Tool rows: name, call id, touched files.
    pub tool_rows: Vec<(&'static str, &'static str, Vec<&'static str>)>,
    pub iteration_limit: f64,
    pub bg_epoch_limit: Option<f64>,
    pub continue_interactive: fn(f64) -> bool,
    pub continue_background: fn(f64) -> bool,
    pub plan_to: AgentPhase,
    /// The one end turn settled otherwise: final text, status, awaits an answer.
    pub end_turn: Cell<Option<(&'static str, UnfinishedStatus, bool)>>,
    pub on_classify: RefCell<Option<Hook>>,
    pub on_success: RefCell<Option<Hook>>,
    pub on_persist: RefCell<Option<Hook>>,
    pub on_tools: RefCell<Option<ToolHook>>,
    pub on_decompose: RefCell<Option<AsyncHook>>,

    pub setups: RefCell<Vec<AgentRunSetupInput>>,
    pub plan_phases: RefCell<Vec<AgentPhase>>,
    pub parses: Cell<usize>,
    pub reflections: RefCell<Vec<DispatchReflectionParams>>,
    pub end_turns: RefCell<Vec<DispatchEndTurnParams>>,
    pub tool_turns: RefCell<Vec<ExecuteToolCallsParams>>,
    pub successes: RefCell<Vec<String>>,
    pub classified: Cell<usize>,
    pub persisted: Cell<usize>,
    pub synthesized: Cell<usize>,
    pub usage: RefCell<Vec<Recorded>>,
    pub checkpoints: RefCell<Vec<BudgetCheckpointParams>>,
}

impl Port {
    pub fn new() -> Self {
        Self::named("mock")
    }

    pub fn named(name: &str) -> Self {
        Self {
            provider: Rc::new(Provider(name.into())),
            reflection: None,
            decision: ReflectionDecision::Continue,
            tool_rows: Vec::new(),
            iteration_limit: 10.0,
            bg_epoch_limit: None,
            continue_interactive: |_| false,
            continue_background: |_| false,
            plan_to: AgentPhase::Executing,
            end_turn: Cell::new(None),
            on_classify: RefCell::default(),
            on_success: RefCell::default(),
            on_persist: RefCell::default(),
            on_tools: RefCell::default(),
            on_decompose: RefCell::default(),
            setups: RefCell::default(),
            plan_phases: RefCell::default(),
            parses: Cell::new(0),
            reflections: RefCell::default(),
            end_turns: RefCell::default(),
            tool_turns: RefCell::default(),
            successes: RefCell::default(),
            classified: Cell::new(0),
            persisted: Cell::new(0),
            synthesized: Cell::new(0),
            usage: RefCell::default(),
            checkpoints: RefCell::default(),
        }
    }

    /// The canonical tool row of the original's `toolResults`.
    pub fn tool(mut self, name: &'static str, id: &'static str, touched: &[&'static str]) -> Self {
        self.tool_rows.push((name, id, touched.to_vec()));
        self
    }

    pub fn rows(rows: &[(&'static str, &'static str, Vec<&'static str>)]) -> ToolTurnResult {
        ToolTurnResult {
            trace: rows
                .iter()
                .map(|(name, id, touched)| ToolTurnRow {
                    row: ToolTraceRow {
                        tool_name: (*name).into(),
                        tool_call_id: (*id).into(),
                        success: true,
                        args: None,
                        result_text: None,
                    },
                    error_category: None,
                    touched_files: Some(touched.iter().map(|f| (*f).to_owned()).collect()),
                })
                .collect(),
            ..ToolTurnResult::default()
        }
    }
}

impl SetupPort for Port {
    fn setup_run(&self, i: AgentRunSetupInput) -> LocalFuture<'static, Result<RunSetup, AppError>> {
        self.setups.borrow_mut().push(i);
        let session: SessionRef = Rc::new(RefCell::new(Session::default()));
        ready(Ok(RunSetup {
            system_prompt: "sys".into(),
            session,
            execution_journal: Rc::new(RefCell::new(ExecutionJournal::new(&"".into()))),
            memory_refresher: None,
            identity_key: "id-1".into(),
            fallback_provider: Rc::new(Provider("fallback".into())),
            iteration_health: Rc::new(IterationHealthTracker::new()),
            metric_id: "metric-1".into(),
            enable_goal_detection: false,
            learned_insights: None,
            instinct_user_id: None,
        }))
    }
    fn with_run_task_context(
        &self,
        _input: AgentRunSetupInput,
        run: LocalFuture<'static, Result<AgentRunResult, AppError>>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>> {
        run
    }
    fn build_policy_seed(&self) -> Result<PolicySeed, AppError> {
        Ok(SEED)
    }
}

impl IterationPort for Port {
    fn prepare_iteration(&self, _p: PrepareIterationParams) -> Result<PreparedIteration, AppError> {
        let assignment = SupervisorAssignment {
            role: SupervisorRole::Executor,
            provider_name: self.provider.name(),
            model_id: Some("mock-model".into()),
            provider: self.provider.clone(),
            reason: "test".into(),
            trace_source: None,
            assignment_version: None,
            catalog_version: None,
            served_by: None,
            substitution: None,
        };
        Ok(PreparedIteration {
            execution_strategy: SupervisorExecutionStrategy {
                task: TaskClassification {
                    r#type: TaskType::CodeGeneration,
                    complexity: TaskComplexity::Simple,
                    criticality: TaskCriticality::Low,
                },
                planner: assignment.clone(),
                executor: assignment.clone(),
                reviewer: assignment.clone(),
                synthesizer: assignment.clone(),
                uses_multiple_providers: false,
                provider_pinned: false,
            },
            active_prompt: "active".into(),
            turn_context: "ctx".into(),
            current_assignment: assignment,
            current_provider: self.provider.clone(),
            current_tool_definitions: Vec::new(),
            current_tool_names: Vec::new(),
        })
    }
    fn maybe_compact_session(
        &self,
        _session: &SessionRef,
        _provider_name: &str,
        _model_id: Option<&str>,
        _system_prompt: &JsString,
        _tool_chars: f64,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn trim_context_window(&self, _session: &SessionRef, _mode: TrimMode) -> Result<(), AppError> {
        Ok(())
    }
}

impl AccountingPort for Port {
    fn record_execution_trace(&self, _p: RecordExecutionTraceParams) -> Result<(), AppError> {
        Ok(())
    }
    /// The Budget half of `engine/accounting.ts`'s `recordProviderUsage`.
    fn record_provider_usage(
        &self,
        provider_name: &str,
        usage: Option<&TokenUsage>,
        model_id: Option<&str>,
    ) -> Result<(), AppError> {
        self.usage.borrow_mut().push(Recorded {
            provider: provider_name.into(),
            usage: usage.cloned(),
            model: model_id.map(str::to_owned),
        });
        debit_run_budget(usage, provider_name, model_id);
        Ok(())
    }
    fn classify_failure_for_verdict(
        &self,
        _provider: &str,
    ) -> Result<FailureVerdictContribution, AppError> {
        self.classified.set(self.classified.get() + 1);
        if let Some(hook) = self.on_classify.borrow().as_ref() {
            hook();
        }
        Ok(FailureVerdictContribution::default())
    }
    fn record_health_success(&self, provider: &str) -> Result<(), AppError> {
        self.successes.borrow_mut().push(provider.into());
        if let Some(hook) = self.on_success.borrow().as_ref() {
            hook();
        }
        Ok(())
    }
}

impl CheckpointPort for Port {
    fn save_budget_exceeded_checkpoint(
        &self,
        p: BudgetCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.checkpoints.borrow_mut().push(p);
        ready(Ok(()))
    }
}

impl PhasePort for Port {
    fn parse_reflection_decision(
        &self,
        _p: ParseReflectionDecisionParams,
    ) -> LocalFuture<'static, Result<ParsedReflectionDecision, AppError>> {
        self.parses.set(self.parses.get() + 1);
        ready(Ok(ParsedReflectionDecision {
            decision: self.decision,
            was_override: false,
        }))
    }
    fn dispatch_reflection(
        &self,
        p: DispatchReflectionParams,
    ) -> LocalFuture<'static, Result<ReflectionDispatchResult, AppError>> {
        let result = self
            .reflection
            .clone()
            .unwrap_or_else(|| ReflectionDispatchResult {
                agent_state: AgentState {
                    phase: AgentPhase::Complete,
                    ..p.agent_state.clone()
                },
                terminal: true,
                reason: Some("done".into()),
                awaits_answer: false,
                extend_requested: false,
            });
        self.reflections.borrow_mut().push(p);
        ready(Ok(result))
    }
    fn dispatch_end_turn(
        &self,
        p: DispatchEndTurnParams,
    ) -> LocalFuture<'static, Result<EndTurnDispatchResult, AppError>> {
        let once = self.end_turn.take();
        let result = EndTurnDispatchResult {
            agent_state: AgentState {
                phase: AgentPhase::Complete,
                ..p.agent_state.clone()
            },
            final_text: once.map_or_else(|| p.response_text.clone(), |o| o.0.into()),
            continue_run: false,
            terminal_status: once.map(|o| o.1),
            awaits_answer: once.is_some_and(|o| o.2),
        };
        self.end_turns.borrow_mut().push(p);
        ready(Ok(result))
    }
    fn handle_plan_phase(
        &self,
        p: PlanPhaseParams,
    ) -> LocalFuture<'static, Result<PlanPhaseResult, AppError>> {
        self.plan_phases.borrow_mut().push(p.agent_state.phase);
        ready(Ok(PlanPhaseResult {
            agent_state: AgentState {
                phase: self.plan_to,
                ..p.agent_state
            },
            r#yield: None,
        }))
    }
    fn decompose_goals_if_planning(
        &self,
        p: GoalDecompositionParams,
    ) -> LocalFuture<'static, Result<AgentState, AppError>> {
        match self.on_decompose.borrow().as_ref() {
            Some(hook) => {
                let call = hook();
                Box::pin(async move {
                    call.await;
                    Ok(p.agent_state)
                })
            }
            None => ready(Ok(p.agent_state)),
        }
    }
}

impl ToolPort for Port {
    fn execute_tool_calls(
        &self,
        p: ExecuteToolCallsParams,
    ) -> LocalFuture<'static, Result<ToolTurnResult, AppError>> {
        self.tool_turns.borrow_mut().push(p.clone());
        match self.on_tools.borrow().as_ref() {
            Some(hook) => hook(p),
            None => ready(Ok(Self::rows(&self.tool_rows))),
        }
    }
    fn phase_refuses(&self, _tool_name: &str, _phase: AgentPhase) -> bool {
        false
    }
}

impl LimitPort for Port {
    fn get_interactive_iteration_limit(&self) -> Result<f64, AppError> {
        Ok(self.iteration_limit)
    }
    fn get_background_epoch_iteration_limit(&self) -> Result<f64, AppError> {
        Ok(self.bg_epoch_limit.unwrap_or(self.iteration_limit))
    }
    fn can_auto_continue_background_epoch(&self, n: f64) -> Result<bool, AppError> {
        Ok((self.continue_background)(n))
    }
    fn can_auto_continue_interactive_epoch(&self, n: f64) -> Result<bool, AppError> {
        Ok((self.continue_interactive)(n))
    }
    fn on_epoch_rollover(
        &self,
        _continued: bool,
        _epoch: f64,
        _agent_state: AgentState,
    ) -> Result<LocalFuture<'static, Result<(), AppError>>, AppError> {
        Ok(ready(Ok(())))
    }
    fn get_live_interactive_token_budget(&self) -> Result<f64, AppError> {
        Ok(100_000.0)
    }
    fn get_live_output_token_cap(&self) -> Result<f64, AppError> {
        Ok(100_000.0)
    }
    fn render_interactive_budget_exceeded(&self) -> LocalFuture<'static, Result<(), AppError>> {
        ready(Ok(()))
    }
    fn on_budget_config_changed(&self, _listener: BudgetListener) -> Result<Unsubscribe, AppError> {
        Ok(Box::new(|| {}))
    }
}

impl TerminalPort for Port {
    fn synthesize_final(
        &self,
        _state: &AgentState,
        _mode: RunnerMode,
        _terminal: Terminal,
    ) -> Result<SynthesizedFinal, AppError> {
        self.synthesized.set(self.synthesized.get() + 1);
        Ok(SynthesizedFinal {
            text: "final-answer".into(),
            summary: "summary".into(),
        })
    }
    fn persist_terminal(
        &self,
        _p: PersistTerminalParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.persisted.set(self.persisted.get() + 1);
        if let Some(hook) = self.on_persist.borrow().as_ref() {
            hook();
        }
        ready(Ok(()))
    }
    fn build_result_projection(
        &self,
        p: ResultProjectionParams,
    ) -> Result<AgentRunResultProjection, AppError> {
        Ok(AgentRunResultProjection {
            provider: self.provider.name(),
            model: Some("mock-model".into()),
            catalog_version: "cat-1".into(),
            assignment_version: 1.0,
            workspace_id: None,
            touched_files: p.touched_files,
            tool_trace: p
                .tool_trace
                .iter()
                .map(|t| WorkerToolTrace {
                    tool_name: t.tool_name.clone(),
                    tool_call_id: None,
                    success: t.success,
                    summary: "".into(),
                    timestamp: 0.0,
                    workspace_id: None,
                    args: None,
                })
                .collect(),
            verification_results: Vec::new(),
            review_findings: Vec::new(),
            artifacts: Vec::new(),
        })
    }
}

// ── a run ───────────────────────────────────────────────────────────────────

pub struct Io {
    pub mode: RunnerMode,
    pub signal: AbortSignal,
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

/// `mkIO`: a signal nobody aborts.
pub fn io(mode: RunnerMode) -> Io {
    Io {
        mode,
        signal: AbortController::new().signal().clone(),
    }
}

pub fn request() -> AgentRunRequest {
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
    }
}

/// How `drive` moves the clock between its 5 s strides. No real time passes.
#[derive(Clone, Copy, PartialEq)]
pub enum Pace {
    /// Once everything runnable has run.
    Idle,
    /// The original's: after two turns, so that time also passes while a call is still open.
    TwoTurns,
}

/// `drive`: advances the clock by 5 s until the run settles.
pub async fn drive_on(
    plane: Rc<dyn ControlPlane>,
    clock: &FakeClock,
    stream: SilentStreamPort,
    port: Rc<Port>,
    request: AgentRunRequest,
    io: Io,
    pace: Pace,
) -> AgentRunResult {
    let runner = V2AgentRunner::new(V2RunnerDeps {
        control_plane: plane,
        gateway: Rc::new(ModelGateway::new(stream)),
        port,
        clock: Rc::new(clock.clone()),
    });
    let task = sb_rt::start(runner.run(request, Rc::new(io)));
    for _ in 0..5000 {
        match pace {
            Pace::Idle => sb_rt::set_immediate().await,
            Pace::TwoTurns => {
                sb_rt::yield_now().await;
                sb_rt::yield_now().await;
            }
        }
        if let Some(result) = task.peek() {
            return result.unwrap();
        }
        clock.advance(5000.0);
    }
    panic!("the run does not settle");
}

pub async fn drive(
    plane: &Rc<Plane>,
    stream: SilentStreamPort,
    port: &Rc<Port>,
    request: AgentRunRequest,
    io: Io,
) -> AgentRunResult {
    drive_on(
        plane.clone(),
        &plane.clock,
        stream,
        port.clone(),
        request,
        io,
        Pace::Idle,
    )
    .await
}

// ── the run-budget file's ground truth ──────────────────────────────────────

/// What the scripted calls billed, and how many were made outside any run's Budget.
#[derive(Default)]
pub struct Ledger {
    pub input: Cell<f64>,
    pub output: Cell<f64>,
    pub unscoped: Cell<usize>,
}

impl Ledger {
    pub fn bill(&self, usage: &TokenUsage) {
        self.input.set(self.input.get() + usage.input_tokens);
        self.output.set(self.output.get() + usage.output_tokens);
    }

    /// An auxiliary call as the orchestrator books it: through the run's Budget funnel, after an
    /// await, from inside a port future.
    pub async fn auxiliary(self: Rc<Self>, spent: TokenUsage) {
        sb_rt::yield_now().await;
        if run_budget().is_none() {
            self.unscoped.set(self.unscoped.get() + 1);
        }
        debit_run_budget(Some(&spent), "mock", Some("mock-model"));
        self.bill(&spent);
    }
}

/// Who a reply says served it.
pub fn served(provider: &str, model: &str) -> Option<ProviderServedBy> {
    Some(ProviderServedBy {
        provider: provider.into(),
        model: Some(model.into()),
    })
}
