//! A scripted orchestrator port under the real runner, control plane and model gateway, with a
//! `FakeClock`. It stands in for `agent-core/engine/port.ts` (not ported): it records what the
//! runner asks of it and answers as the case scripts.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::agent_core::events::agent_event::{AgentEvent, EmittableEvent, ProgressInput};
use sb_contracts::agent_core::routing::routing_types::{
    TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, StepResult};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason,
    TokenUsage as ProviderUsage, ToolCall, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::supervisor::supervisor_types::{ToolTraceRow, WorkerToolTrace};
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::budget::{self, BudgetDeps};
use sb_engine::agent_core::runner::agent_runner::{
    AgentRunRequest, AgentRunResult, AgentRunner, IOStrategy, RunnerMode,
};
use sb_engine::agent_core::runner::orchestrator_port::*;
use sb_engine::agent_core::runner::v2_agent_runner::{V2AgentRunner, V2RunnerDeps};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::control::control_plane::{ControlPlaneDeps, create_control_plane};
use sb_kernel::agent_core::control::iteration_health_core_adapter::IterationHealthCoreAdapter;
use sb_kernel::agent_core::control::policy::PolicySeed;
use sb_kernel::agent_core::engine::phase_write_access::phase_allows_writes;
use sb_kernel::agent_core::model::model_gateway::{ModelGateway, silent_stream_port};
use sb_kernel::agents::iteration_health_tracker::IterationHealthTracker;
use sb_rt::agent_core::control::clock::{Clock, FakeClock};
use sb_rt::{AbortController, AbortSignal, Thrown};
use sb_session::agents::orchestrator_session_manager::{Session, SessionRef};
use sb_turn::agents::orchestrator_supervisor_routing::{
    SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRole,
};
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;

pub use sb_config::config::config_types::defaults::DEFAULT_TASK_CONFIG;
pub use sb_config::config::config_types::types::tasks::TaskConfig;

/// The provider's answer to its k-th call (from 0).
pub type Script = Rc<dyn Fn(usize) -> Result<ProviderResponse, AppError>>;

pub fn reply(text: &str) -> ProviderResponse {
    ProviderResponse {
        text: text.into(),
        tool_calls: Vec::new(),
        stop_reason: StopReason::EndTurn,
        usage: Some(ProviderUsage {
            input_tokens: 5.0,
            output_tokens: 5.0,
            total_tokens: 10.0,
            cache_creation_input_tokens: None,
            cache_read_input_tokens: None,
            cache_read_field: None,
        }),
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

pub fn call(id: &str, name: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: name.into(),
        input: Value::Object(Object::new()),
        provider_metadata: None,
    }
}

pub fn tools(text: &str, calls: &[(&str, &str)]) -> ProviderResponse {
    ProviderResponse {
        tool_calls: calls.iter().map(|(id, name)| call(id, name)).collect(),
        stop_reason: StopReason::ToolUse,
        ..reply(text)
    }
}

pub fn truncated() -> ProviderResponse {
    ProviderResponse {
        stop_reason: StopReason::MaxTokens,
        ..reply("truncated…")
    }
}

/// The answers in order, the last one for every call after it.
pub fn script(steps: Vec<Result<ProviderResponse, AppError>>) -> Script {
    Rc::new(move |k| steps[k.min(steps.len() - 1)].clone())
}

pub fn answers(steps: Vec<ProviderResponse>) -> Script {
    script(steps.into_iter().map(Ok).collect())
}

/// One model call, as the provider's stream was handed it.
pub struct Sent {
    pub phase: AgentPhase,
    pub tools: Vec<String>,
}

/// What the runner asked of the port and said on its bus.
#[derive(Default)]
pub struct Seen {
    /// The port's run-level calls, in order.
    pub order: Vec<&'static str>,
    pub setups: Vec<AgentRunSetupInput>,
    pub contexts: Vec<AgentRunSetupInput>,
    pub sent: Vec<Sent>,
    /// The session's input-token count and the tool-schema chars at each compaction check.
    pub compactions: Vec<(Option<f64>, f64)>,
    pub tool_turns: Vec<ExecuteToolCallsParams>,
    pub rollovers: Vec<(bool, f64)>,
    pub checkpoints: Vec<EpochCheckpointParams>,
    pub terminals: Vec<Terminal>,
    pub persisted: Vec<PersistTerminalParams>,
    /// The providers whose failure was classified.
    pub classified: Vec<String>,
    pub events: Vec<EmittableEvent>,
}

pub struct World {
    pub clock: FakeClock,
    pub tracker: Rc<IterationHealthTracker>,
    pub session: SessionRef,
    pub seen: RefCell<Seen>,
    script: Script,
    deps: BudgetDeps,
    stream_calls: Cell<usize>,
    /// Every tool call fails.
    failing_tools: bool,
    visible: RefCell<JsString>,
    end_turn_blocked: bool,
}

/// One run, as a case sets it up.
pub struct Case {
    pub mode: RunnerMode,
    pub script: Script,
    pub task_config: TaskConfig,
    pub request: AgentRunRequest,
    pub abort: AbortController,
    pub failing_tools: bool,
    /// The end-turn handler settles the run as blocked.
    pub end_turn_blocked: bool,
}

impl Case {
    pub fn new(mode: RunnerMode, script: Script) -> Self {
        Self {
            mode,
            script,
            task_config: DEFAULT_TASK_CONFIG,
            request: request(),
            abort: AbortController::new(),
            failing_tools: false,
            end_turn_blocked: false,
        }
    }

    /// One iteration an epoch, `max_epochs` epochs.
    pub fn epochs(mut self, max_epochs: f64) -> Self {
        self.task_config.background_epoch_max_iterations = 1.0;
        self.task_config.background_max_epochs = max_epochs;
        self
    }

    /// Plays the run to its end on the fake clock.
    pub fn run(self) -> (AgentRunResult, Rc<World>) {
        sb_rt::run(async move { self.play().await }).expect("runtime")
    }

    async fn play(self) -> (AgentRunResult, Rc<World>) {
        let world = Rc::new(World {
            clock: FakeClock::new(1000.0),
            tracker: Rc::new(IterationHealthTracker::new()),
            session: Rc::new(RefCell::new(Session::default())),
            seen: RefCell::default(),
            script: self.script,
            deps: budget_deps(self.task_config),
            stream_calls: Cell::new(0),
            failing_tools: self.failing_tools,
            visible: RefCell::new("".into()),
            end_turn_blocked: self.end_turn_blocked,
        });
        let io = Rc::new(Io {
            mode: self.mode,
            signal: self.abort.signal().clone(),
            world: world.clone(),
        });
        let run = sb_rt::start(runner(&world).run(self.request, io));
        let done: Rc<RefCell<Option<Result<AgentRunResult, AppError>>>> = Rc::default();
        let settled = done.clone();
        run.react(move |result| {
            settled.replace(Some(result.clone()));
        });
        for _ in 0..5000 {
            sb_rt::set_immediate().await;
            if done.borrow().is_some() {
                break;
            }
            world.clock.advance(5000.0);
        }
        let result = done.borrow_mut().take().expect("the run does not end");
        (result.expect("the run threw"), world)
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

fn budget_deps(task_config: TaskConfig) -> BudgetDeps {
    BudgetDeps {
        unified_budget_manager: Rc::new(|| None),
        task_config,
        max_iterations: None,
        stream_initial_timeout_ms: 600_000.0,
        stream_stall_timeout_ms: 300_000.0,
    }
}

/// A port over nothing, for the factory's cases (`ported_surfaces`).
#[allow(dead_code)]
pub fn idle_port() -> (Rc<dyn OrchestratorPort>, Rc<ModelGateway>, PolicySeed) {
    let world = Rc::new(World {
        clock: FakeClock::new(0.0),
        tracker: Rc::new(IterationHealthTracker::new()),
        session: Rc::new(RefCell::new(Session::default())),
        seen: RefCell::default(),
        script: answers(vec![reply("done")]),
        deps: budget_deps(DEFAULT_TASK_CONFIG),
        stream_calls: Cell::new(0),
        failing_tools: false,
        visible: RefCell::new("".into()),
        end_turn_blocked: false,
    });
    let seed = budget::build_policy_seed(&world.deps).expect("seed");
    (Rc::new(Port(world.clone())), Rc::new(gateway(&world)), seed)
}

fn gateway(world: &Rc<World>) -> ModelGateway {
    let w = world.clone();
    ModelGateway::new(silent_stream_port(move |args| {
        let w = w.clone();
        async move {
            let context = args
                .turn_context
                .map(|c| c.to_string_lossy())
                .unwrap_or_default();
            w.seen.borrow_mut().sent.push(Sent {
                phase: phase_named(&context),
                tools: args
                    .tool_definitions
                    .iter()
                    .map(|t| t.name.clone())
                    .collect(),
            });
            let k = w.stream_calls.get();
            w.stream_calls.set(k + 1);
            (w.script)(k)
        }
    }))
}

fn runner(world: &Rc<World>) -> V2AgentRunner {
    let clock: Rc<dyn Clock> = Rc::new(world.clock.clone());
    let tracker = world.tracker.clone();
    let control_plane = create_control_plane(ControlPlaneDeps {
        clock: clock.clone(),
        seed: budget::build_policy_seed(&world.deps).expect("seed"),
        create_health_core: Box::new(move || {
            Rc::new(IterationHealthCoreAdapter::new(tracker.clone(), "mock"))
        }),
        learning: None,
        ring_capacity: None,
    });
    V2AgentRunner::new(V2RunnerDeps {
        control_plane,
        gateway: Rc::new(gateway(world)),
        port: Rc::new(Port(world.clone())),
        clock,
    })
}

fn phase_named(name: &str) -> AgentPhase {
    [
        AgentPhase::Planning,
        AgentPhase::Executing,
        AgentPhase::Reflecting,
        AgentPhase::Replanning,
    ]
    .into_iter()
    .find(|p| p.as_str() == name)
    .unwrap_or(AgentPhase::Complete)
}

struct Io {
    mode: RunnerMode,
    signal: AbortSignal,
    world: Rc<World>,
}

impl IOStrategy for Io {
    fn mode(&self) -> RunnerMode {
        self.mode
    }
    fn on_event(&self, event: ProgressInput) -> Result<(), Thrown> {
        if let ProgressInput::Event(event) = event {
            let AgentEvent { body, .. } = *event;
            self.world.seen.borrow_mut().events.push(body);
        }
        Ok(())
    }
    fn deliver_final(&self, _text: &JsString, _state: &AgentState) -> Result<(), Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        self.signal.clone()
    }
}

struct Provider;

#[async_trait::async_trait(?Send)]
impl IAIProvider for Provider {
    fn name(&self) -> String {
        "mock".into()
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
        Err(AppError::new("the stream port is scripted"))
    }
}

struct Port(Rc<World>);

fn ready<T: 'static>(value: T) -> LocalFuture<'static, Result<T, AppError>> {
    Box::pin(std::future::ready(Ok(value)))
}

impl SetupPort for Port {
    fn setup_run(
        &self,
        input: AgentRunSetupInput,
    ) -> LocalFuture<'static, Result<RunSetup, AppError>> {
        let mut seen = self.0.seen.borrow_mut();
        seen.order.push("setup_run");
        seen.setups.push(input);
        ready(RunSetup {
            system_prompt: "sys".into(),
            session: self.0.session.clone(),
            execution_journal: Rc::new(RefCell::new(ExecutionJournal::new(&"".into()))),
            memory_refresher: None,
            identity_key: "id-1".into(),
            fallback_provider: Rc::new(Provider),
            iteration_health: self.0.tracker.clone(),
            metric_id: "metric-1".into(),
            enable_goal_detection: false,
            learned_insights: None,
            instinct_user_id: None,
        })
    }

    fn with_run_task_context(
        &self,
        input: AgentRunSetupInput,
        run: LocalFuture<'static, Result<AgentRunResult, AppError>>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>> {
        let w = self.0.clone();
        w.seen.borrow_mut().contexts.push(input);
        Box::pin(async move {
            w.seen.borrow_mut().order.push("context_enter");
            let result = run.await;
            w.seen.borrow_mut().order.push("context_exit");
            result
        })
    }

    fn build_policy_seed(&self) -> Result<PolicySeed, AppError> {
        budget::build_policy_seed(&self.0.deps)
    }
}

impl IterationPort for Port {
    fn prepare_iteration(&self, p: PrepareIterationParams) -> Result<PreparedIteration, AppError> {
        let provider: Rc<dyn IAIProvider> = Rc::new(Provider);
        let assignment = SupervisorAssignment {
            role: SupervisorRole::Executor,
            provider_name: "mock".into(),
            model_id: Some("mock-model".into()),
            provider: provider.clone(),
            reason: "test".into(),
            trace_source: None,
            assignment_version: None,
            catalog_version: None,
            served_by: None,
            substitution: None,
        };
        let tool = |name: &str| ToolDefinition {
            name: name.into(),
            description: format!("Mock {name}"),
            input_schema: Object::new(),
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
            turn_context: p.agent_state.phase.as_str().into(),
            current_assignment: assignment,
            current_provider: provider,
            current_tool_definitions: vec![tool("file_read"), tool("file_write")],
            current_tool_names: vec!["file_read".into(), "file_write".into()],
        })
    }

    fn maybe_compact_session(
        &self,
        session: &SessionRef,
        _provider_name: &str,
        _model_id: Option<&str>,
        _system_prompt: &JsString,
        tool_chars: f64,
    ) -> Result<(), AppError> {
        let last = session.borrow().last_input_tokens;
        self.0
            .seen
            .borrow_mut()
            .compactions
            .push((last, tool_chars));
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
    fn record_provider_usage(
        &self,
        _provider_name: &str,
        _usage: Option<&ProviderUsage>,
        _model_id: Option<&str>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn classify_failure_for_verdict(
        &self,
        provider: &str,
    ) -> Result<FailureVerdictContribution, AppError> {
        self.0.seen.borrow_mut().classified.push(provider.into());
        let _ = self.0.tracker.record_failure(provider);
        Ok(FailureVerdictContribution::default())
    }
    fn record_health_success(&self, _provider: &str) -> Result<(), AppError> {
        self.0.tracker.record_success();
        Ok(())
    }
}

impl CheckpointPort for Port {
    fn save_budget_exceeded_checkpoint(
        &self,
        _p: BudgetCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        ready(())
    }
    fn save_rolling_checkpoint(
        &self,
        p: EpochCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.0.seen.borrow_mut().checkpoints.push(p);
        ready(())
    }
}

impl PhasePort for Port {
    fn parse_reflection_decision(
        &self,
        p: ParseReflectionDecisionParams,
    ) -> LocalFuture<'static, Result<ParsedReflectionDecision, AppError>> {
        let text = p.response_text.to_string_lossy();
        let decision = if text.contains("**DONE**") {
            ReflectionDecision::Done
        } else if text.contains("**REPLAN**") {
            ReflectionDecision::Replan
        } else {
            ReflectionDecision::Continue
        };
        ready(ParsedReflectionDecision {
            decision,
            was_override: false,
        })
    }

    fn dispatch_reflection(
        &self,
        p: DispatchReflectionParams,
    ) -> LocalFuture<'static, Result<ReflectionDispatchResult, AppError>> {
        let phase = match p.decision {
            ReflectionDecision::Replan => AgentPhase::Replanning,
            _ => AgentPhase::Executing,
        };
        ready(ReflectionDispatchResult {
            agent_state: AgentState {
                phase,
                ..p.agent_state
            },
            terminal: matches!(p.decision, ReflectionDecision::Done),
            reason: None,
            awaits_answer: false,
            extend_requested: false,
        })
    }

    fn dispatch_end_turn(
        &self,
        p: DispatchEndTurnParams,
    ) -> LocalFuture<'static, Result<EndTurnDispatchResult, AppError>> {
        self.0.visible.replace(p.response_text.clone());
        ready(EndTurnDispatchResult {
            agent_state: p.agent_state,
            final_text: p.response_text,
            continue_run: false,
            terminal_status: self.0.end_turn_blocked.then_some(UnfinishedStatus::Blocked),
            awaits_answer: false,
        })
    }

    fn handle_plan_phase(
        &self,
        p: PlanPhaseParams,
    ) -> LocalFuture<'static, Result<PlanPhaseResult, AppError>> {
        ready(PlanPhaseResult {
            agent_state: AgentState {
                phase: AgentPhase::Executing,
                ..p.agent_state
            },
            r#yield: None,
        })
    }

    fn decompose_goals_if_planning(
        &self,
        p: GoalDecompositionParams,
    ) -> LocalFuture<'static, Result<AgentState, AppError>> {
        ready(p.agent_state)
    }
}

impl ToolPort for Port {
    /// Records each call as a step. Three steps since the last reflection, or two failures, move
    /// an executing state to reflecting.
    fn execute_tool_calls(
        &self,
        p: ExecuteToolCallsParams,
    ) -> LocalFuture<'static, Result<ToolTurnResult, AppError>> {
        let success = !self.0.failing_tools;
        let mut state = p.state.clone();
        let mut trace = Vec::new();
        for c in &p.calls {
            state.step_results.push(StepResult {
                tool_name: c.name.to_string(),
                success,
                summary: format!("{} a.cs", c.name).as_str().into(),
                timestamp: 0.0,
                error_category: None,
                input_signature: None,
                target_path: None,
                command: None,
            });
            trace.push(ToolTurnRow {
                row: ToolTraceRow {
                    tool_name: c.name.to_string(),
                    tool_call_id: c.id.as_str().unwrap().to_string_lossy(),
                    success,
                    args: None,
                    result_text: None,
                },
                error_category: None,
                touched_files: (c.name == "file_write").then(|| vec!["a.cs".into()]),
            });
        }
        let reflect = (!p.calls.is_empty())
            && (state.step_results.len().is_multiple_of(3)
                || (!success && state.step_results.len() >= 2));
        if reflect && state.phase == AgentPhase::Executing {
            state.phase = AgentPhase::Reflecting;
        }
        state.iteration += 1.0;
        self.0.seen.borrow_mut().tool_turns.push(p);
        ready(ToolTurnResult {
            trace,
            advanced_state: Some(state),
            progress_signal: None,
        })
    }

    fn phase_refuses(&self, tool_name: &str, phase: AgentPhase) -> bool {
        tool_name == "file_write" && !phase_allows_writes(phase)
    }
}

impl LimitPort for Port {
    fn get_interactive_iteration_limit(&self) -> Result<f64, AppError> {
        Ok(budget::get_interactive_iteration_limit(&self.0.deps))
    }
    fn get_background_epoch_iteration_limit(&self) -> Result<f64, AppError> {
        Ok(budget::get_background_epoch_iteration_limit(&self.0.deps))
    }
    fn can_auto_continue_background_epoch(&self, n: f64) -> Result<bool, AppError> {
        Ok(budget::can_auto_continue_background_epoch(&self.0.deps, n))
    }
    fn can_auto_continue_interactive_epoch(&self, n: f64) -> Result<bool, AppError> {
        Ok(budget::can_auto_continue_interactive_epoch(&self.0.deps, n))
    }
    fn on_epoch_rollover(
        &self,
        continued: bool,
        epoch: f64,
        _agent_state: AgentState,
    ) -> Result<LocalFuture<'static, Result<(), AppError>>, AppError> {
        self.0.seen.borrow_mut().rollovers.push((continued, epoch));
        Ok(ready(()))
    }
    fn get_live_interactive_token_budget(&self) -> Result<f64, AppError> {
        budget::get_live_interactive_token_budget(&self.0.deps)
    }
    fn get_live_output_token_cap(&self) -> Result<f64, AppError> {
        budget::resolve_live_output_token_cap(&self.0.deps)
    }
    fn render_interactive_budget_exceeded(&self) -> LocalFuture<'static, Result<(), AppError>> {
        ready(())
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
        terminal: Terminal,
    ) -> Result<SynthesizedFinal, AppError> {
        self.0.seen.borrow_mut().terminals.push(terminal);
        let text = self.0.visible.borrow().clone();
        let text = if text.units().is_empty() {
            "synthesized".into()
        } else {
            text
        };
        Ok(SynthesizedFinal {
            summary: text.clone(),
            text,
        })
    }

    fn persist_terminal(
        &self,
        p: PersistTerminalParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let mut seen = self.0.seen.borrow_mut();
        seen.order.push("persist_terminal");
        seen.persisted.push(p);
        ready(())
    }

    fn build_result_projection(
        &self,
        p: ResultProjectionParams,
    ) -> Result<AgentRunResultProjection, AppError> {
        Ok(AgentRunResultProjection {
            provider: "mock".into(),
            model: Some("mock-model".into()),
            catalog_version: "c1".into(),
            assignment_version: 1.0,
            workspace_id: None,
            touched_files: p.touched_files,
            tool_trace: p
                .tool_trace
                .into_iter()
                .map(|t| WorkerToolTrace {
                    tool_name: t.tool_name,
                    tool_call_id: Some(t.tool_call_id),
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
