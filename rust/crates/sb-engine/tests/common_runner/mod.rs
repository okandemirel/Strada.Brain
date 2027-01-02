//! `W7-ENG1/runner.ts` again, in Rust: the scripted world a recorded case describes.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::agent_core::control::budget::{Budget, BudgetSlice, ChildBudget, TokenUsage};
use sb_contracts::agent_core::control::run_clock::RunClockView;
use sb_contracts::agent_core::events::agent_event::{AgentEvent, EmittableEvent, ProgressInput};
use sb_contracts::agent_core::routing::routing_types::{
    TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, StepResult};
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, ProviderCapabilities, ProviderResponse, ProviderServedBy,
    StopReason, TokenUsage as ProviderUsage, ToolCall, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::supervisor::supervisor_types::{
    ArtifactKind, ReviewSeverity, ReviewSource, ToolTraceRow, VerificationStatus,
    WorkerArtifactMetadata, WorkerReviewFinding, WorkerToolTrace, WorkerUsageEvent,
    WorkerVerificationResult,
};
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::tasks::types::{
    GoalContext, TaskProgressKind, TaskProgressSignal, TaskWorkspacePolicy,
};
use sb_contracts::traits::ParentRun;
use sb_contracts::{AppError, CarriedUsage, LocalFuture, LostUsagePart};
use sb_engine::agent_core::runner::agent_runner::{
    AgentRunRequest, AgentRunResult, AgentRunner, IOStrategy, RunnerMode, VisibleChunk,
    to_worker_run_result,
};
use sb_engine::agent_core::runner::orchestrator_port::*;
use sb_engine::agent_core::runner::v2_agent_runner::{V2AgentRunner, V2RunnerDeps};
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_kernel::agent_core::control::control_plane::{ControlPlaneDeps, create_control_plane};
use sb_kernel::agent_core::control::iteration_health_core_adapter::IterationHealthCoreAdapter;
use sb_kernel::agent_core::control::policy::{PolicySeed, RunMode};
use sb_kernel::agent_core::engine::instinct_scope::InstinctOwner;
use sb_kernel::agent_core::events::event_bus::{AgentRunEventBus, LiveSink};
use sb_kernel::agent_core::model::model_gateway::{ModelGateway, silent_stream_port};
use sb_kernel::agent_core::runner::v2_agent_runner::{ControlPlane, OpenRunResult};
use sb_kernel::agents::iteration_health_tracker::IterationHealthTracker;
use sb_log::get_log_ring_buffer;
use sb_rt::agent_core::control::clock::{Clock, FakeClock};
use sb_rt::{
    AbortController, AbortReason, AbortSignal, CancelReason, CancelToken, ScopeLevel, Task, Thrown,
    TokenResource, VerdictCause,
};
use sb_session::agents::orchestrator_session_manager::{Session, SessionRef};
use sb_turn::agents::orchestrator_supervisor_routing::{
    SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRole,
};
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;

const SPIN: u32 = 400;

// ── values ──────────────────────────────────────────────────────────────────────────────────

fn list(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

fn obj<const N: usize>(members: [(&str, Value); N]) -> Value {
    Value::Object(
        members
            .into_iter()
            .filter(|(_, v)| !matches!(v, Value::Undefined))
            .collect::<Object>(),
    )
}

fn json(v: &Value) -> String {
    stringify(v).unwrap()
}

fn s(v: &str) -> Value {
    v.into()
}

fn js(v: &JsString) -> Value {
    Value::String(v.clone())
}

/// `?? null`.
fn opt(v: Option<&str>) -> Value {
    v.map_or(Value::Null, Into::into)
}

/// Left out when absent.
fn undef(v: Option<&str>) -> Value {
    v.map_or(Value::Undefined, Into::into)
}

/// The recorder writes `Infinity` as `"inf"`.
fn num(n: f64) -> Value {
    if n == f64::INFINITY {
        s("inf")
    } else {
        Value::Number(n)
    }
}

fn strs(items: &[String]) -> Value {
    list(items.iter().map(|i| s(i)))
}

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|v| !matches!(v, Value::Undefined))
}

fn text(v: &Value, key: &str) -> Option<JsString> {
    get(v, key).and_then(Value::as_str).cloned()
}

fn lossy(v: &Value, key: &str) -> Option<String> {
    text(v, key).map(|t| t.to_string_lossy())
}

fn number(v: &Value, key: &str) -> Option<f64> {
    get(v, key).and_then(Value::as_number)
}

fn flag(v: &Value, key: &str) -> Option<bool> {
    get(v, key).and_then(Value::as_bool)
}

fn array(v: &Value, key: &str) -> Option<Vec<Value>> {
    match get(v, key) {
        Some(Value::Array(items)) => Some(items.clone()),
        _ => None,
    }
}

/// `list?.[Math.min(i, length - 1)]`.
fn nth(v: &Value, key: &str, i: usize) -> Option<Value> {
    let items = array(v, key)?;
    let at = i.min(items.len().checked_sub(1)?);
    items.get(at).cloned()
}

fn phase_of(name: &str) -> AgentPhase {
    match name {
        "planning" => AgentPhase::Planning,
        "executing" => AgentPhase::Executing,
        "reflecting" => AgentPhase::Reflecting,
        "replanning" => AgentPhase::Replanning,
        "complete" => AgentPhase::Complete,
        "failed" => AgentPhase::Failed,
        other => panic!("phase {other}"),
    }
}

fn reason_of(v: &Value) -> CancelReason {
    let scope = match lossy(v, "scope").as_deref() {
        Some("task") => ScopeLevel::Task,
        _ => ScopeLevel::Call,
    };
    match lossy(v, "kind").unwrap().as_str() {
        "user-cancel" => CancelReason::UserCancel,
        "task-winddown" => CancelReason::TaskWinddown,
        "first-success-satisfied" => CancelReason::FirstSuccessSatisfied,
        "parent-cancelled" => CancelReason::ParentCancelled {
            root_cause: Rc::new(reason_of(get(v, "rootCause").unwrap())),
        },
        "provider-stall" => CancelReason::ProviderStall { scope },
        "hard-timeout" => CancelReason::HardTimeout { scope },
        "task-inactivity" => CancelReason::TaskInactivity,
        "budget-exhausted" => CancelReason::BudgetExhausted {
            resource: match lossy(v, "resource").as_deref() {
                Some("cost") => TokenResource::Cost,
                _ => TokenResource::Tokens,
            },
        },
        "verdict-stop" => CancelReason::VerdictStop {
            cause: match lossy(v, "cause").as_deref() {
                Some("health") => VerdictCause::Health,
                _ => VerdictCause::LoopDetected,
            },
        },
        other => panic!("cancel reason {other}"),
    }
}

/// An error of the class `of.name` names.
fn named(message: String, of: &Value) -> AppError {
    let mut error = AppError::new(message);
    if let Some(name) = lossy(of, "name").filter(|name| !name.is_empty()) {
        error.name = name;
    }
    error
}

// ── the world ───────────────────────────────────────────────────────────────────────────────

struct World {
    x: Value,
    round: Cell<u32>,
    tick: Cell<u32>,
    spinning: Cell<bool>,
    calls: Cell<f64>,
    counts: RefCell<HashMap<&'static str, usize>>,
    trace: RefCell<Vec<String>>,
    abort: AbortController,
    clock: FakeClock,
    tracker: Rc<IterationHealthTracker>,
    session: SessionRef,
    budget: RefCell<Option<Rc<dyn Budget>>>,
    token: RefCell<Option<CancelToken>>,
    heard: RefCell<Vec<String>>,
    listener: RefCell<Option<BudgetListener>>,
    acked: Cell<bool>,
    dropped: Cell<f64>,
    stream_calls: Cell<usize>,
}

impl World {
    fn push(&self, line: &str) {
        let line = format!("{}.{} {line}", self.round.get(), self.tick.get());
        self.trace.borrow_mut().push(line);
    }

    /// Traced, counted, cancelled at the k-th call, made to throw.
    fn call(&self, method: &'static str, args: Value) -> Result<usize, AppError> {
        self.push(&format!("{method} {}", json(&args)));
        let k = {
            let mut counts = self.counts.borrow_mut();
            let count = counts.entry(method).or_insert(0);
            *count += 1;
            *count - 1
        };
        self.calls.set(self.calls.get() + 1.0);
        if number(&self.x, "abortAt") == Some(self.calls.get()) {
            self.abort.abort(AbortReason::Aborted);
        }
        // The task token cancelled for a reason of its own, not through the caller's signal.
        if let Some(cancel) = get(&self.x, "cancelTask")
            && number(cancel, "at") == Some(self.calls.get())
            && let Some(token) = self.token.borrow().as_ref()
        {
            token.cancel(reason_of(get(cancel, "reason").unwrap()));
        }
        if let Some(fail) = get(&self.x, "fail")
            && lossy(fail, "method").as_deref() == Some(method)
            && number(fail, "nth") == Some(k as f64)
        {
            let message = lossy(fail, "message").unwrap_or_else(|| format!("{method} broke"));
            return Err(named(message, fail));
        }
        Ok(k)
    }

    /// `wait(ms)`, an async function of its own.
    fn wait(&self, ms: Option<f64>) -> Task<()> {
        let clock = self.clock.clone();
        let ms = ms.filter(|ms| *ms != 0.0);
        sb_rt::start(async move {
            if let Some(ms) = ms {
                let timer = Task::pending();
                let done = timer.clone();
                clock.set_timer(ms, Box::new(move || done.settle(())));
                timer.await;
            }
        })
    }

    fn number(&self, key: &str) -> f64 {
        number(&self.x, key).unwrap_or(0.0)
    }

    fn assignment(&self, provider: Rc<dyn IAIProvider>) -> SupervisorAssignment {
        SupervisorAssignment {
            role: SupervisorRole::Executor,
            provider_name: lossy(&self.x, "providerName").unwrap(),
            model_id: lossy(&self.x, "modelId"),
            provider,
            reason: "test".into(),
            trace_source: None,
            assignment_version: None,
            catalog_version: None,
            served_by: None,
            substitution: None,
        }
    }

    fn seed(&self) -> PolicySeed {
        PolicySeed {
            stream_initial_timeout_ms: 600_000.0,
            stream_stall_timeout_ms: 300_000.0,
            provider_first_response_ms: 90_000.0,
            task_inactivity_ms: self.number("inactivityMs"),
            min_inactivity_over_stream_ratio: 2.0,
            output_token_cap: number(&self.x, "outputCap").unwrap_or(f64::INFINITY),
            cost_cap_usd: number(&self.x, "costCap").unwrap_or(f64::INFINITY),
            task_hard_ms: None,
        }
    }
}

// ── provider, io, sinks ─────────────────────────────────────────────────────────────────────

struct Provider(String);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Provider {
    fn name(&self) -> String {
        self.0.clone()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    fn model(&self) -> Option<String> {
        Some("m-1".into())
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

struct Io {
    world: Rc<World>,
    acked: Cell<bool>,
    mode: RunnerMode,
    signal: AbortSignal,
}

impl IOStrategy for Io {
    fn mode(&self) -> RunnerMode {
        self.mode
    }
    /// What the channel hears, without the beat of the acknowledgement's sleep.
    fn on_event(&self, event: ProgressInput) -> Result<(), Thrown> {
        let ProgressInput::Event(event) = event else {
            panic!("the run hands its events on as they are");
        };
        match &event.body {
            EmittableEvent::Heartbeat { source }
                if source.as_str() == "loop-yield" && !self.acked.get() =>
            {
                return Ok(());
            }
            EmittableEvent::IntentAck { .. } => self.acked.set(true),
            _ => {}
        }
        let line = list([
            s(event.body.event_type()),
            Value::Bool(event.base.parent_run_id.is_some()),
            match &event.body {
                EmittableEvent::ModelCallStarted { .. } => Value::Null,
                other => body(other),
            },
        ]);
        let heard = {
            let mut heard = self.world.heard.borrow_mut();
            heard.push(json(&line));
            heard.len()
        };
        if number(&self.world.x, "ioThrowAt") == Some(heard as f64) {
            return Err(Thrown("io broke".to_owned()));
        }
        Ok(())
    }
    fn visible_sink(&self) -> Option<Rc<dyn Fn(VisibleChunk)>> {
        let world = self.world.clone();
        Some(Rc::new(move |_| {
            world.push("the run wrote to the token sink")
        }))
    }
    fn deliver_final(&self, _text: &JsString, _state: &AgentState) -> Result<(), Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        self.signal.clone()
    }
}

struct Recorded(Rc<World>);

/// The body of an event, keys as the original writes them.
fn body(event: &EmittableEvent) -> Value {
    use EmittableEvent as E;
    let usage = |u: &ProviderUsage| {
        obj([
            ("inputTokens", num(u.input_tokens)),
            ("outputTokens", num(u.output_tokens)),
            ("totalTokens", num(u.total_tokens)),
            (
                "cacheCreationInputTokens",
                u.cache_creation_input_tokens.map_or(Value::Undefined, num),
            ),
            (
                "cacheReadInputTokens",
                u.cache_read_input_tokens.map_or(Value::Undefined, num),
            ),
        ])
    };
    match event {
        E::RunStarted { prompt, mode } => obj([("prompt", js(prompt)), ("mode", s(mode))]),
        E::RunEnding { reason } => obj([("reason", s(reason))]),
        E::RunEnded { status } => obj([("status", s(status.as_str()))]),
        E::StepStarted { step, phase } | E::StepCompleted { step, phase } => {
            obj([("step", num(*step)), ("phase", s(phase.as_str()))])
        }
        E::PhaseChanged { from, to } => obj([("from", s(from.as_str())), ("to", s(to.as_str()))]),
        E::EpochRolled { epoch } => obj([("epoch", num(*epoch))]),
        E::Backoff { ms, reason } => obj([("ms", num(*ms)), ("reason", s(reason))]),
        E::IntentAck { summary } => obj([("summary", js(summary))]),
        E::ModelCallStarted {
            provider,
            model,
            streaming: _,
        } => obj([
            ("provider", s(provider)),
            ("model", undef(model.as_deref())),
        ]),
        E::ModelDelta { channel, text } => {
            obj([("channel", s(channel.as_str())), ("text", js(text))])
        }
        E::ModelToolCall {
            tool_name,
            tool_call_id,
        }
        | E::ToolStarted {
            tool_name,
            tool_call_id,
        } => obj([
            ("toolName", s(tool_name)),
            ("toolCallId", tool_call_id.clone()),
        ]),
        E::ModelCallFinished {
            stop_reason,
            empty,
            usage: spent,
        } => obj([
            ("stopReason", s(stop_reason.as_str())),
            ("empty", Value::Bool(*empty)),
            ("usage", spent.as_ref().map_or(Value::Undefined, usage)),
        ]),
        E::ToolFinished {
            tool_name,
            tool_call_id,
            success,
            error_category,
            touched_files,
        } => obj([
            ("toolName", s(tool_name)),
            ("toolCallId", tool_call_id.clone()),
            ("success", Value::Bool(*success)),
            ("errorCategory", undef(error_category.as_deref())),
            (
                "touchedFiles",
                touched_files.as_deref().map_or(Value::Undefined, strs),
            ),
        ]),
        E::Narrative { signal } => obj([(
            "signal",
            obj([
                ("kind", s(signal.kind.as_str())),
                ("message", js(&signal.message)),
            ]),
        )]),
        E::Heartbeat { source } => obj([("source", s(source.as_str()))]),
        E::AskUser {
            question,
            visible_text,
        } => obj([
            ("question", js(question)),
            ("visibleText", js(visible_text)),
        ]),
        E::ShowPlan { visible_text } => obj([("visibleText", js(visible_text))]),
        E::Error {
            message,
            category,
            cancel_reason,
        } => obj([
            ("message", js(message)),
            ("category", undef(category.as_deref())),
            (
                "cancelReason",
                cancel_reason
                    .as_ref()
                    .map_or(Value::Undefined, |r| s(r.kind())),
            ),
        ]),
        E::Capability { message } => obj([("message", js(message))]),
    }
}

impl LiveSink for Recorded {
    fn id(&self) -> &str {
        "rec"
    }
    fn deliver(&self, event: &Rc<AgentEvent>) -> Result<(), Thrown> {
        let world = &self.0;
        // The beat of the acknowledgement's sleep, which the port leaves out.
        if matches!(event.body, EmittableEvent::Heartbeat { source } if source.as_str() == "loop-yield")
            && !world.acked.get()
        {
            world.dropped.set(world.dropped.get() + 1.0);
            return Ok(());
        }
        if matches!(event.body, EmittableEvent::IntentAck { .. }) {
            world.acked.set(true);
            world.tick.set(0);
        }
        let line = list([
            num(event.base.seq - world.dropped.get()),
            num(event.base.ts),
            s(event.body.event_type()),
            body(&event.body),
        ]);
        world.push(&format!("event {}", json(&line)));
        Ok(())
    }
}

struct Plane {
    world: Rc<World>,
    made_id: bool,
    plane: Rc<dyn ControlPlane>,
}

impl ControlPlane for Plane {
    fn open_run(
        &self,
        mode: RunMode,
        parent_clock_view: Option<Rc<dyn RunClockView>>,
        child_budget: Option<ChildBudget>,
    ) -> OpenRunResult {
        let args = list([
            s(mode.as_str()),
            Value::Bool(parent_clock_view.is_some()),
            Value::Bool(child_budget.is_some()),
        ]);
        self.world.push(&format!("openRun {}", json(&args)));
        let opened = self.plane.open_run(mode, parent_clock_view, child_budget);
        *self.world.budget.borrow_mut() = Some(opened.budget.clone());
        *self.world.token.borrow_mut() = Some(opened.clock.task_token());
        opened
    }

    fn open_bus(
        &self,
        run_id: &str,
        io: Rc<dyn IOStrategy>,
        parent_run_id: Option<&str>,
    ) -> Rc<dyn AgentRunEventBus> {
        // The time and the random part of an id the run made for itself are left off.
        let named = |id: &str| {
            if self.made_id && id.starts_with("run-") && sb_js::len16(id) == 19 {
                return "run-*".to_owned();
            }
            id.to_owned()
        };
        let args = list([s(&named(run_id)), opt(parent_run_id.map(named).as_deref())]);
        self.world.push(&format!("openBus {}", json(&args)));
        let bus = self.plane.open_bus(run_id, io, parent_run_id);
        let _ = bus.add_sink(Rc::new(Recorded(self.world.clone())));
        bus
    }
}

// ── the port ────────────────────────────────────────────────────────────────────────────────

struct Port(Rc<World>);

fn ready<T: 'static>(value: Result<T, AppError>) -> LocalFuture<'static, Result<T, AppError>> {
    Box::pin(std::future::ready(value))
}

fn state(s_: &AgentState) -> Value {
    list([
        s(s_.phase.as_str()),
        num(s_.iteration),
        num(s_.reflection_override_count),
        list(s_.learned_insights.iter().map(js)),
        num(s_.step_results.len() as f64),
        Value::Bool(s_.loop_detection_blocked),
    ])
}

fn scope(run: Option<&Rc<dyn ParentRun>>) -> Value {
    run.map_or(Value::Null, |r| {
        list([
            Value::Bool(r.signal().aborted()),
            opt(r.metric_id().as_deref()),
            opt(r.instinct_user_id().as_deref()),
            num(r.budget().remaining_output_tokens()),
            num(r.clock_view().remaining_task_ms()),
        ])
    })
}

fn next(phase: Option<String>, from: AgentState) -> AgentState {
    match phase {
        Some(phase) => AgentState {
            phase: phase_of(&phase),
            ..from
        },
        None => from,
    }
}

/// The parts of the request that setup only hands on.
fn passed_on(i: &AgentRunSetupInput) -> Value {
    let attachments = i.attachments.as_ref().map_or(Value::Null, |all| {
        list(all.iter().map(|a| {
            obj([
                ("type", s(a.r#type.as_str())),
                ("name", s(&a.name)),
                ("url", undef(a.url.as_deref())),
                ("mimeType", undef(a.mime_type.as_deref())),
                ("size", a.size.map_or(Value::Undefined, num)),
            ])
        }))
    });
    let content = match &i.user_content {
        None => s("absent"),
        Some(None) => Value::Null,
        Some(Some(UserContent::Text(text))) => js(text),
        Some(Some(UserContent::Blocks(blocks))) => list(blocks.iter().map(|b| match b {
            MessageContent::Text { text } => obj([("type", s("text")), ("text", js(text))]),
            other => panic!("block {other:?}"),
        })),
    };
    list([
        attachments,
        content,
        i.goal_context.as_ref().map_or(Value::Null, |g| {
            obj([("rootId", s(&g.root_id)), ("nodeId", s(&g.node_id))])
        }),
        opt(i.workspace_lease.as_ref().map(|l| l.id()).as_deref()),
        i.workspace_lease_retained.map_or(Value::Null, Value::Bool),
        opt(i.workspace_policy.map(TaskWorkspacePolicy::as_str)),
    ])
}

impl SetupPort for Port {
    fn setup_run(&self, i: AgentRunSetupInput) -> LocalFuture<'static, Result<RunSetup, AppError>> {
        let w = self.0.clone();
        Box::pin(async move {
            w.call(
                "setupRun",
                list([
                    js(&i.prompt),
                    s(&i.chat_id),
                    s(&i.channel_type),
                    opt(i.user_id.as_deref()),
                    opt(i.conversation_id.as_deref()),
                    s(i.mode.as_str()),
                    opt(i.task_run_id.as_deref()),
                    i.instinct_owner.as_ref().map_or(Value::Null, |o| {
                        obj([("userId", undef(o.user_id.as_deref()))])
                    }),
                    opt(i.parent_metric_id.as_deref()),
                    opt(i.assigned_provider.as_deref()),
                    opt(i.assigned_model.as_deref()),
                    opt(i.monitor_scope.as_deref()),
                ]),
            )?;
            if flag(&w.x, "ext") == Some(true) {
                w.push(&format!("setupInput {}", json(&passed_on(&i))));
                if let Some(on_usage) = &i.on_usage {
                    on_usage(WorkerUsageEvent {
                        provider: "aux".into(),
                        model: None,
                        input_tokens: 1.0,
                        output_tokens: 2.0,
                        cache_creation_input_tokens: None,
                        cache_read_input_tokens: None,
                    })
                    .unwrap();
                }
            }
            w.wait(number(&w.x, "setupMs")).await;
            Ok(RunSetup {
                system_prompt: "sys".into(),
                session: w.session.clone(),
                execution_journal: Rc::new(RefCell::new(ExecutionJournal::new(&"".into()))),
                memory_refresher: None,
                identity_key: "id-1".into(),
                fallback_provider: Rc::new(Provider(lossy(&w.x, "providerName").unwrap())),
                iteration_health: w.tracker.clone(),
                metric_id: lossy(&w.x, "metricId").unwrap(),
                enable_goal_detection: flag(&w.x, "goals").unwrap(),
                learned_insights: array(&w.x, "insights")
                    .map(|a| a.iter().filter_map(|i| i.as_str().cloned()).collect()),
                instinct_user_id: lossy(&w.x, "instinctUserId"),
            })
        })
    }

    fn with_run_task_context(
        &self,
        i: AgentRunSetupInput,
        run: LocalFuture<'static, Result<AgentRunResult, AppError>>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>> {
        match self.0.call(
            "withRunTaskContext",
            list([s(&i.chat_id), s(i.mode.as_str())]),
        ) {
            Ok(_) => run,
            Err(e) => ready(Err(e)),
        }
    }

    fn build_policy_seed(&self) -> Result<PolicySeed, AppError> {
        self.0.call("buildPolicySeed", list([]))?;
        Ok(self.0.seed())
    }
}

impl IterationPort for Port {
    fn prepare_iteration(&self, p: PrepareIterationParams) -> Result<PreparedIteration, AppError> {
        let w = &self.0;
        let affinity = p.tool_turn_affinity.as_ref().map_or(Value::Undefined, |a| {
            obj([
                ("role", s(a.role.as_str())),
                ("providerName", s(&a.provider_name)),
                ("modelId", undef(a.model_id.as_deref())),
                (
                    "provider",
                    obj([
                        ("name", s(&a.provider.name())),
                        ("model", s("m-1")),
                        ("capabilities", obj([])),
                    ]),
                ),
                ("reason", s(&a.reason)),
                (
                    "servedBy",
                    a.served_by.as_ref().map_or(Value::Undefined, served),
                ),
            ])
        });
        let k = w.call(
            "prepareIteration",
            list([
                js(&p.prompt),
                s(&p.identity_key),
                state(&p.agent_state),
                js(&p.system_prompt),
                affinity,
                Value::Bool(p.enable_goal_detection),
            ]),
        )?;
        let step = nth(&w.x, "prepared", k).unwrap_or(Value::Null);
        let provider: Rc<dyn IAIProvider> = Rc::new(Provider(lossy(&w.x, "providerName").unwrap()));
        let assignment = w.assignment(provider.clone());
        let mut current = assignment.clone();
        if flag(&step, "unnamed") == Some(true) {
            current.provider_name = String::new();
        }
        let tools = array(&step, "tools")
            .unwrap_or_default()
            .iter()
            .map(|t| ToolDefinition {
                name: lossy(t, "name").unwrap(),
                description: lossy(t, "description").unwrap(),
                input_schema: get(t, "input_schema")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap(),
            })
            .collect();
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
                synthesizer: assignment,
                uses_multiple_providers: false,
                provider_pinned: false,
            },
            active_prompt: "active".into(),
            turn_context: text(&step, "turnContext").unwrap_or_else(|| "ctx".into()),
            current_assignment: current,
            current_provider: provider,
            current_tool_definitions: tools,
            current_tool_names: Vec::new(),
        })
    }

    fn maybe_compact_session(
        &self,
        _session: &SessionRef,
        provider_name: &str,
        model_id: Option<&str>,
        system_prompt: &JsString,
        tool_chars: f64,
    ) -> Result<(), AppError> {
        self.0.call(
            "maybeCompactSession",
            list([
                s(provider_name),
                opt(model_id),
                js(system_prompt),
                num(tool_chars),
            ]),
        )?;
        Ok(())
    }

    fn trim_context_window(&self, _session: &SessionRef, mode: TrimMode) -> Result<(), AppError> {
        self.0.call("trimContextWindow", list([s(mode.as_str())]))?;
        Ok(())
    }
}

fn served(by: &ProviderServedBy) -> Value {
    obj([
        ("provider", s(&by.provider)),
        ("model", undef(by.model.as_deref())),
    ])
}

impl AccountingPort for Port {
    fn record_execution_trace(&self, p: RecordExecutionTraceParams) -> Result<(), AppError> {
        self.0.call(
            "recordExecutionTrace",
            list([
                opt(p.chat_id.as_deref()),
                s(&p.identity_key),
                s(&p.assignment.provider_name),
                opt(p.assignment.model_id.as_deref()),
                p.assignment.served_by.as_ref().map_or(Value::Null, served),
                s(p.phase),
                s(p.task.r#type.as_str()),
                opt(p.task_run_id.as_deref()),
            ]),
        )?;
        Ok(())
    }

    fn record_provider_usage(
        &self,
        provider_name: &str,
        usage: Option<&ProviderUsage>,
        model_id: Option<&str>,
    ) -> Result<(), AppError> {
        self.0.call(
            "recordProviderUsage",
            list([
                s(provider_name),
                usage.map_or(Value::Null, |u| {
                    list([num(u.input_tokens), num(u.output_tokens)])
                }),
                opt(model_id),
            ]),
        )?;
        let budget = self.0.budget.borrow().clone().unwrap();
        budget.debit(TokenUsage {
            input_tokens: usage.map_or(0.0, |u| u.input_tokens),
            output_tokens: usage.map_or(0.0, |u| u.output_tokens),
            cost_usd: Some(usage.map_or(0.0, |u| u.output_tokens) / 1000.0),
        });
        Ok(())
    }

    fn note_served_by(&self, served_by: Option<&ProviderServedBy>) -> Result<(), AppError> {
        self.0.call(
            "noteServedBy",
            list([served_by.map_or(Value::Null, served)]),
        )?;
        Ok(())
    }

    fn classify_failure_for_verdict(
        &self,
        provider: &str,
    ) -> Result<FailureVerdictContribution, AppError> {
        let w = &self.0;
        let k = w.call("classifyFailureForVerdict", list([s(provider)]))?;
        let _ = w.tracker.record_failure(provider);
        let reason = nth(&w.x, "classify", k).unwrap_or(Value::Null);
        Ok(FailureVerdictContribution {
            task_cancel_reason: lossy(&reason, "kind").map(|kind| match kind.as_str() {
                "user-cancel" => sb_rt::CancelReason::UserCancel,
                "provider-stall" => sb_rt::CancelReason::ProviderStall {
                    scope: sb_rt::ScopeLevel::Call,
                },
                "hard-timeout" => sb_rt::CancelReason::HardTimeout {
                    scope: sb_rt::ScopeLevel::Call,
                },
                other => panic!("reason {other}"),
            }),
        })
    }

    fn record_health_success(&self, provider: &str) -> Result<(), AppError> {
        self.0.call("recordHealthSuccess", list([s(provider)]))?;
        self.0.tracker.record_success();
        Ok(())
    }
}

impl CheckpointPort for Port {
    fn save_budget_exceeded_checkpoint(
        &self,
        p: BudgetCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let w = self.0.clone();
        Box::pin(async move {
            w.call(
                "saveBudgetExceededCheckpoint",
                list([
                    s(&p.task_id),
                    s(&p.chat_id),
                    opt(p.user_id.as_deref()),
                    undef(p.channel_type.as_deref()),
                    opt(p.conversation_id.as_deref()),
                    js(&p.last_user_message),
                    num(p.used),
                    num(p.budget),
                    strs(&p.touched_files),
                ]),
            )?;
            w.wait(number(&w.x, "saveMs")).await;
            Ok(())
        })
    }

    fn save_rolling_checkpoint(
        &self,
        p: EpochCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let result = self.0.call(
            "saveRollingCheckpoint",
            list([
                s(&p.task_id),
                s(&p.chat_id),
                opt(p.user_id.as_deref()),
                undef(p.channel_type.as_deref()),
                opt(p.conversation_id.as_deref()),
                js(&p.last_user_message),
                num(p.epoch),
                list(p.touched_files.iter().map(js)),
            ]),
        );
        ready(result.map(|_| ()))
    }
}

fn final_step(v: &Value) -> (AgentPhase, Option<String>) {
    (
        phase_of(&lossy(v, "phase").unwrap_or_else(|| "executing".into())),
        None,
    )
}

impl PhasePort for Port {
    fn parse_reflection_decision(
        &self,
        p: ParseReflectionDecisionParams,
    ) -> LocalFuture<'static, Result<ParsedReflectionDecision, AppError>> {
        let w = &self.0;
        let k = w.call(
            "parseReflectionDecision",
            list([
                state(&p.agent_state),
                js(&p.response_text),
                s(&p.provider_name),
                opt(p.model_id.as_deref()),
            ]),
        );
        ready(k.map(|k| {
            let a = nth(&w.x, "parse", k).unwrap_or(Value::Null);
            ParsedReflectionDecision {
                decision: match lossy(&a, "decision").as_deref() {
                    Some("REPLAN") => ReflectionDecision::Replan,
                    Some("DONE") => ReflectionDecision::Done,
                    Some("DONE_WITH_SUGGESTIONS") => ReflectionDecision::DoneWithSuggestions,
                    _ => ReflectionDecision::Continue,
                },
                was_override: flag(&a, "wasOverride") == Some(true),
            }
        }))
    }

    fn dispatch_reflection(
        &self,
        p: DispatchReflectionParams,
    ) -> LocalFuture<'static, Result<ReflectionDispatchResult, AppError>> {
        let w = &self.0;
        let k = w.call(
            "dispatchReflection",
            list([
                s(p.mode.as_str()),
                state(&p.agent_state),
                s(p.decision.as_str()),
                js(&p.response_text),
                s(&p.chat_id),
                scope(p.run_scope.as_ref()),
            ]),
        );
        ready(k.map(|k| {
            let a = nth(&w.x, "reflection", k)
                .unwrap_or_else(|| obj([("terminal", Value::Bool(true))]));
            ReflectionDispatchResult {
                agent_state: next(lossy(&a, "phase"), p.agent_state),
                terminal: flag(&a, "terminal") == Some(true),
                reason: lossy(&a, "reason"),
                awaits_answer: flag(&a, "awaits") == Some(true),
                extend_requested: flag(&a, "extend") == Some(true),
            }
        }))
    }

    fn dispatch_end_turn(
        &self,
        p: DispatchEndTurnParams,
    ) -> LocalFuture<'static, Result<EndTurnDispatchResult, AppError>> {
        let w = &self.0;
        let k = w.call(
            "dispatchEndTurn",
            list([
                s(p.mode.as_str()),
                state(&p.agent_state),
                js(&p.response_text),
                s(&p.chat_id),
                scope(p.run_scope.as_ref()),
            ]),
        );
        ready(k.map(|k| {
            let a = nth(&w.x, "endTurn", k).unwrap_or(Value::Null);
            EndTurnDispatchResult {
                agent_state: next(lossy(&a, "phase"), p.agent_state),
                final_text: "f".into(),
                continue_run: flag(&a, "continueRun") == Some(true),
                terminal_status: match lossy(&a, "status").as_deref() {
                    Some("failed") => Some(UnfinishedStatus::Failed),
                    Some("blocked") => Some(UnfinishedStatus::Blocked),
                    _ => None,
                },
                awaits_answer: flag(&a, "awaits") == Some(true),
            }
        }))
    }

    fn handle_plan_phase(
        &self,
        p: PlanPhaseParams,
    ) -> LocalFuture<'static, Result<PlanPhaseResult, AppError>> {
        let w = &self.0;
        let k = w.call(
            "handlePlanPhase",
            list([
                s(p.mode.as_str()),
                state(&p.agent_state),
                js(&p.response_text),
                s(&p.provider_name),
                opt(p.model_id.as_deref()),
                s(&p.chat_id),
                num(p.tool_call_count),
            ]),
        );
        ready(k.map(|k| {
            let a = nth(&w.x, "plan", k).unwrap_or(Value::Null);
            let shown = get(&a, "yield").map(|y| {
                let visible_text = text(y, "visibleText").unwrap();
                match lossy(y, "kind").as_deref() {
                    Some("show_plan") => PlanPhaseYield::ShowPlan { visible_text },
                    Some("ask_user") => PlanPhaseYield::AskUser {
                        question: text(y, "question").unwrap(),
                        visible_text,
                    },
                    Some("plan_review") => PlanPhaseYield::PlanReview { visible_text },
                    _ => PlanPhaseYield::GoalHandoff { visible_text },
                }
            });
            PlanPhaseResult {
                agent_state: AgentState {
                    phase: final_step(&a).0,
                    ..p.agent_state
                },
                r#yield: shown,
            }
        }))
    }

    fn decompose_goals_if_planning(
        &self,
        p: GoalDecompositionParams,
    ) -> LocalFuture<'static, Result<AgentState, AppError>> {
        let k = self.0.call(
            "decomposeGoalsIfPlanning",
            list([
                state(&p.agent_state),
                js(&p.response_text),
                s(&p.chat_id),
                p.signal
                    .as_ref()
                    .map_or(Value::Null, |signal| Value::Bool(signal.aborted())),
            ]),
        );
        ready(k.map(|_| p.agent_state))
    }
}

impl ToolPort for Port {
    fn execute_tool_calls(
        &self,
        p: ExecuteToolCallsParams,
    ) -> LocalFuture<'static, Result<ToolTurnResult, AppError>> {
        let w = self.0.clone();
        Box::pin(async move {
            let ids = |calls: &[ToolCall]| list(calls.iter().map(|c| c.id.clone()));
            let k = w.call(
                "executeToolCalls",
                list([
                    ids(&p.calls),
                    state(&p.state),
                    js(&p.response_text),
                    scope(Some(&p.run_scope)),
                    ids(&p.split.as_made),
                    list(p.split.refusals.iter().map(|r| r.tool_call_id.clone())),
                ]),
            )?;
            let a = nth(&w.x, "tools", k).unwrap_or(Value::Null);
            w.wait(number(&a, "ms")).await;
            let failed: Vec<f64> = array(&a, "failed")
                .unwrap_or_default()
                .iter()
                .filter_map(Value::as_number)
                .collect();
            let touched = array(&a, "touched").map(|t| {
                t.iter()
                    .filter_map(|i| i.as_str().map(JsString::to_string_lossy))
                    .collect::<Vec<_>>()
            });
            let rows: Vec<ToolTurnRow> = p
                .calls
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let bad = failed.contains(&(i as f64));
                    ToolTurnRow {
                        row: ToolTraceRow {
                            tool_name: c.name.to_string(),
                            tool_call_id: c.id.clone(),
                            success: !bad,
                            args: text(&a, "args"),
                            result_text: text(&a, "resultText"),
                        },
                        error_category: bad.then(|| "io".to_owned()),
                        touched_files: touched.clone(),
                    }
                })
                .collect();
            Ok(match lossy(&a, "form").as_deref() {
                Some("nothing") => ToolTurnResult::default(),
                Some("rows") => ToolTurnResult {
                    trace: rows,
                    ..ToolTurnResult::default()
                },
                _ => {
                    let advanced_state = lossy(&a, "phase").map(|phase| {
                        let mut advanced = p.state.clone();
                        advanced.phase = phase_of(&phase);
                        advanced.iteration += 1.0;
                        if let Some(blocked) = flag(&a, "loop") {
                            advanced.loop_detection_blocked = blocked;
                        }
                        advanced
                            .step_results
                            .extend(rows.iter().map(|r| StepResult {
                                tool_name: r.row.tool_name.clone(),
                                success: r.row.success,
                                summary: text(&a, "summary").unwrap_or_else(|| {
                                    format!("{} a.cs", r.row.tool_name).as_str().into()
                                }),
                                timestamp: 0.0,
                                error_category: None,
                                input_signature: None,
                                target_path: None,
                                command: None,
                            }));
                        advanced
                    });
                    ToolTurnResult {
                        advanced_state,
                        progress_signal: get(&a, "signal").map(|signal| TaskProgressSignal {
                            kind: TaskProgressKind::Analysis,
                            message: text(signal, "message").unwrap(),
                            user_summary: None,
                            reason: None,
                            files: None,
                            tool_names: None,
                            delegation_type: None,
                        }),
                        trace: rows,
                    }
                }
            })
        })
    }

    fn phase_refuses(&self, tool_name: &str, phase: AgentPhase) -> bool {
        let args = list([s(tool_name), s(phase.as_str())]);
        self.0.push(&format!("phaseRefuses {}", json(&args)));
        tool_name.starts_with("write") && phase != AgentPhase::Executing
    }
}

impl LimitPort for Port {
    fn get_interactive_iteration_limit(&self) -> Result<f64, AppError> {
        self.0.call("getInteractiveIterationLimit", list([]))?;
        Ok(self.0.number("limit"))
    }
    fn get_background_epoch_iteration_limit(&self) -> Result<f64, AppError> {
        self.0.call("getBackgroundEpochIterationLimit", list([]))?;
        Ok(self.0.number("limit"))
    }
    fn can_auto_continue_background_epoch(&self, n: f64) -> Result<bool, AppError> {
        self.0
            .call("canAutoContinueBackgroundEpoch", list([num(n)]))?;
        Ok(n <= self.0.number("continueBg"))
    }
    fn can_auto_continue_interactive_epoch(&self, n: f64) -> Result<bool, AppError> {
        self.0
            .call("canAutoContinueInteractiveEpoch", list([num(n)]))?;
        Ok(n <= self.0.number("continueInteractive"))
    }
    fn on_epoch_rollover(
        &self,
        continued: bool,
        epoch: f64,
        agent_state: AgentState,
    ) -> Result<LocalFuture<'static, Result<(), AppError>>, AppError> {
        self.0.call(
            "onEpochRollover",
            list([Value::Bool(continued), num(epoch), state(&agent_state)]),
        )?;
        let settled = if number(&self.0.x, "rolloverReject") == Some(epoch) {
            Err(AppError::new("rollover rejected"))
        } else {
            Ok(())
        };
        Ok(
            match number(&self.0.x, "rolloverMs").filter(|ms| *ms != 0.0) {
                None => ready(settled),
                Some(ms) => {
                    let timer = Task::pending();
                    let done = timer.clone();
                    self.0
                        .clock
                        .set_timer(ms, Box::new(move || done.settle(())));
                    Box::pin(async move {
                        timer.await;
                        settled
                    })
                }
            },
        )
    }
    fn get_live_interactive_token_budget(&self) -> Result<f64, AppError> {
        Ok(0.0)
    }
    fn get_live_output_token_cap(&self) -> Result<f64, AppError> {
        self.0.call("getLiveOutputTokenCap", list([]))?;
        Ok(self.0.number("raisedCap"))
    }
    fn render_interactive_budget_exceeded(&self) -> LocalFuture<'static, Result<(), AppError>> {
        ready(
            self.0
                .call("renderInteractiveBudgetExceeded", list([]))
                .map(|_| ()),
        )
    }
    fn on_budget_config_changed(&self, listener: BudgetListener) -> Result<Unsubscribe, AppError> {
        self.0.call("onBudgetConfigChanged", list([]))?;
        *self.0.listener.borrow_mut() = Some(listener);
        let w = self.0.clone();
        Ok(Box::new(move || w.push("unsubscribe")))
    }
}

impl TerminalPort for Port {
    fn synthesize_final(
        &self,
        s_: &AgentState,
        mode: RunnerMode,
        terminal: Terminal,
    ) -> Result<SynthesizedFinal, AppError> {
        self.0.call(
            "synthesizeFinal",
            list([
                state(s_),
                s(mode.as_str()),
                opt(terminal.reason.as_deref()),
                s(terminal.status.as_str()),
            ]),
        )?;
        Ok(SynthesizedFinal {
            text: "final".into(),
            summary: "sum".into(),
        })
    }

    fn persist_terminal(
        &self,
        p: PersistTerminalParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let w = self.0.clone();
        Box::pin(async move {
            w.call(
                "persistTerminal",
                list([
                    state(&p.state),
                    p.cancel_reason
                        .as_ref()
                        .map_or(Value::Null, |r| s(r.kind())),
                    s(p.terminal_status.as_str()),
                    opt(p.terminal_reason.as_deref()),
                ]),
            )?;
            w.wait(number(&w.x, "persistMs")).await;
            Ok(())
        })
    }

    fn build_result_projection(
        &self,
        p: ResultProjectionParams,
    ) -> Result<AgentRunResultProjection, AppError> {
        let trace = list(p.tool_trace.iter().map(|t| {
            obj([
                ("toolName", s(&t.tool_name)),
                ("toolCallId", t.tool_call_id.clone()),
                ("success", Value::Bool(t.success)),
                ("args", t.args.as_ref().map_or(Value::Undefined, js)),
                (
                    "resultText",
                    t.result_text.as_ref().map_or(Value::Undefined, js),
                ),
            ])
        }));
        self.0.call(
            "buildResultProjection",
            list([js(&p.r#final.text), trace, strs(&p.touched_files)]),
        )?;
        let projection = get(&self.0.x, "projection").cloned().unwrap_or(Value::Null);
        let rows = |key: &str| array(&projection, key).unwrap_or_default();
        Ok(AgentRunResultProjection {
            provider: lossy(&self.0.x, "projected").unwrap(),
            model: (flag(&projection, "noModel") != Some(true)).then(|| "pm".into()),
            catalog_version: "c1".into(),
            assignment_version: 2.0,
            workspace_id: lossy(&projection, "workspaceId"),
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
            verification_results: rows("verificationResults")
                .iter()
                .map(|v| WorkerVerificationResult {
                    name: lossy(v, "name").unwrap(),
                    status: VerificationStatus::parse(&lossy(v, "status").unwrap()).unwrap(),
                    summary: text(v, "summary").unwrap(),
                })
                .collect(),
            review_findings: rows("reviewFindings")
                .iter()
                .map(|v| WorkerReviewFinding {
                    source: ReviewSource::parse(&lossy(v, "source").unwrap()).unwrap(),
                    severity: ReviewSeverity::parse(&lossy(v, "severity").unwrap()).unwrap(),
                    message: text(v, "message").unwrap(),
                })
                .collect(),
            artifacts: rows("artifacts")
                .iter()
                .map(|v| WorkerArtifactMetadata {
                    kind: ArtifactKind::parse(&lossy(v, "kind").unwrap()).unwrap(),
                    summary: text(v, "summary").unwrap(),
                    path: lossy(v, "path"),
                })
                .collect(),
        })
    }
}

// ── a run ───────────────────────────────────────────────────────────────────────────────────

struct Parent(Rc<World>);

impl Budget for Parent {
    fn remaining_output_tokens(&self) -> f64 {
        1e9
    }
    fn remaining_cost_usd(&self) -> f64 {
        1e9
    }
    fn input_tokens_seen(&self) -> f64 {
        0.0
    }
    fn debit(&self, usage: TokenUsage) {
        let args = list([num(usage.input_tokens), num(usage.output_tokens)]);
        self.0.push(&format!("parent debit {}", json(&args)));
    }
    fn carve_child(&self, _weight: f64, _total_weight: f64) -> BudgetSlice {
        unreachable!()
    }
    fn raise_output_cap(&self, _new_cap: f64) -> bool {
        false
    }
    fn output_token_cap(&self) -> f64 {
        1e9
    }
    fn spent_output_tokens(&self) -> f64 {
        0.0
    }
}

struct ParentClock(FakeClock, f64);

impl RunClockView for ParentClock {
    fn now(&self) -> f64 {
        self.0.now()
    }
    fn remaining_task_ms(&self) -> f64 {
        self.1
    }
}

fn usage_of(v: &Value) -> ProviderUsage {
    ProviderUsage {
        input_tokens: number(v, "inputTokens").unwrap(),
        output_tokens: number(v, "outputTokens").unwrap(),
        total_tokens: number(v, "totalTokens").unwrap(),
        cache_creation_input_tokens: number(v, "cacheCreationInputTokens"),
        cache_read_input_tokens: number(v, "cacheReadInputTokens"),
        cache_read_field: None,
    }
}

fn served_of(v: &Value) -> ProviderServedBy {
    ProviderServedBy {
        provider: lossy(v, "provider").unwrap(),
        model: lossy(v, "model"),
    }
}

fn response_of(v: &Value) -> ProviderResponse {
    ProviderResponse {
        text: text(v, "text").unwrap(),
        tool_calls: array(v, "toolCalls")
            .unwrap_or_default()
            .iter()
            .map(|c| ToolCall {
                id: get(c, "id").cloned().unwrap(),
                name: lossy(c, "name").unwrap().into(),
                input: get(c, "input").cloned().unwrap(),
                provider_metadata: None,
            })
            .collect(),
        stop_reason: match lossy(v, "stopReason").unwrap().as_str() {
            "end_turn" => StopReason::EndTurn,
            "tool_use" => StopReason::ToolUse,
            "max_tokens" => StopReason::MaxTokens,
            "stop_sequence" => StopReason::StopSequence,
            other => panic!("stop reason {other}"),
        },
        usage: get(v, "usage").map(usage_of),
        served_by: get(v, "servedBy").map(served_of),
        meta: None,
        auxiliary_usage: get(v, "auxiliaryUsage").map(usage_of),
    }
}

async fn stream_step(
    w: Rc<World>,
    system: JsString,
    signal: Option<AbortSignal>,
    tools: usize,
    turn_context: Option<JsString>,
    live: Option<Rc<dyn Fn()>>,
) -> Result<ProviderResponse, AppError> {
    w.call(
        "stream",
        list([
            js(&system),
            turn_context.as_ref().map_or(Value::Null, js),
            num(tools as f64),
            signal
                .as_ref()
                .map_or(Value::Null, |signal| Value::Bool(signal.aborted())),
        ]),
    )?;
    let at = w.stream_calls.get();
    w.stream_calls.set(at + 1);
    let step = nth(&w.x, "stream", at).unwrap();
    if number(&w.x, "raiseAt") == Some((at + 1) as f64) {
        let listener = w.listener.borrow().clone();
        if let Some(listener) = listener {
            listener()?;
        }
    }
    for _ in 0..number(&step, "live").unwrap_or(0.0) as u32 {
        if let Some(live) = &live {
            live();
        }
    }
    if let Some(ms) = number(&step, "ms").filter(|ms| *ms != 0.0) {
        let done: Task<Result<(), AppError>> = Task::pending();
        let timed = done.clone();
        w.clock
            .set_timer(ms, Box::new(move || timed.settle(Ok(()))));
        if let Some(signal) = &signal {
            let aborted = done.clone();
            signal.add_listener(move |_| {
                aborted.settle(Err(AppError::new("aborted")));
                Ok(())
            });
        }
        done.await?;
    }
    if let Some(message) = lossy(&step, "throws") {
        let mut error = named(message, &step);
        let usage = get(&step, "usage").map(usage_of);
        let usage_by: Vec<LostUsagePart> = array(&step, "usageBy")
            .unwrap_or_default()
            .iter()
            .map(|p| LostUsagePart {
                provider: lossy(p, "provider").unwrap(),
                model: lossy(p, "model"),
                usage: usage_of(get(p, "usage").unwrap()),
            })
            .collect();
        if usage.is_some() || !usage_by.is_empty() {
            error.spend = Some(Box::new(CarriedUsage { usage, usage_by }));
        }
        return Err(error);
    }
    Ok(response_of(get(&step, "response").unwrap()))
}

struct Lease(String);

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        self.0.clone()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::GitWorktree
    }
    fn source_root(&self) -> String {
        "/src".into()
    }
    fn lease_root(&self) -> String {
        "/leases".into()
    }
    fn path(&self) -> String {
        "/leases/ws".into()
    }
    fn label(&self) -> Option<String> {
        None
    }
    fn worker_id(&self) -> Option<String> {
        None
    }
    fn created_at(&self) -> f64 {
        0.0
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        Err(AppError::new("not called"))
    }
    async fn release(&self) -> Result<(), AppError> {
        panic!("the run released the caller's lease")
    }
}

fn request_of(w: &Rc<World>) -> AgentRunRequest {
    let r = get(&w.x, "request").unwrap();
    AgentRunRequest {
        prompt: text(r, "prompt").unwrap(),
        chat_id: lossy(r, "chatId").unwrap(),
        channel_type: lossy(r, "channelType").unwrap(),
        conversation_id: lossy(r, "conversationId"),
        user_id: lossy(r, "userId"),
        instinct_owner: get(r, "instinctOwner").map(|o| InstinctOwner {
            user_id: lossy(o, "userId"),
        }),
        task_run_id: lossy(r, "taskRunId"),
        attachments: array(r, "attachments").map(|all| {
            let all = all.iter().map(|a| Attachment {
                r#type: AttachmentType::parse(&lossy(a, "type").unwrap()).unwrap(),
                name: lossy(a, "name").unwrap(),
                url: lossy(a, "url"),
                data: None,
                mime_type: lossy(a, "mimeType"),
                size: number(a, "size"),
            });
            all.collect()
        }),
        user_content: get(r, "userContent").map(|content| match content {
            Value::Null => None,
            Value::String(typed) => Some(UserContent::Text(typed.clone())),
            _ => {
                let blocks = array(r, "userContent").unwrap();
                let blocks = blocks.iter().map(|b| MessageContent::Text {
                    text: text(b, "text").unwrap(),
                });
                Some(UserContent::Blocks(blocks.collect()))
            }
        }),
        assigned_provider: lossy(r, "assignedProvider"),
        assigned_model: lossy(r, "assignedModel"),
        parent_metric_id: lossy(r, "parentMetricId"),
        workspace_lease: lossy(&w.x, "lease")
            .map(|id| Rc::new(Lease(id)) as Rc<dyn WorkspaceLease>),
        workspace_lease_retained: flag(r, "workspaceLeaseRetained"),
        workspace_policy: lossy(r, "workspacePolicy")
            .map(|p| TaskWorkspacePolicy::parse(&p).unwrap()),
        supervisor_mode: None,
        goal_context: get(r, "goalContext").map(|g| GoalContext {
            root_id: lossy(g, "rootId").unwrap(),
            node_id: lossy(g, "nodeId").unwrap(),
        }),
        monitor_scope: lossy(r, "monitorScope"),
        worker_mode: None,
        on_usage: flag(&w.x, "onUsage").map(|_| {
            let w = w.clone();
            Rc::new(move |u: WorkerUsageEvent| {
                let args = list([s(&u.provider), num(u.input_tokens), num(u.output_tokens)]);
                w.push(&format!("onUsage {}", json(&args)));
                Ok(())
            }) as Rc<dyn Fn(_) -> _>
        }),
        interactive_session: None,
        max_epochs: number(r, "maxEpochs"),
        parent_clock_view: number(&w.x, "parentClock")
            .map(|ms| Rc::new(ParentClock(w.clock.clone(), ms)) as Rc<dyn RunClockView>),
        child_budget: get(&w.x, "childBudget").map(|c| ChildBudget {
            slice: BudgetSlice {
                output_tokens: number(c, "outputTokens").unwrap(),
                cost_usd: number(c, "costUsd").unwrap(),
            },
            parent: Rc::new(Parent(w.clone())),
        }),
    }
}

fn result_line(r: &AgentRunResult) -> Value {
    list([
        s(r.status.as_str()),
        js(&r.final_text),
        js(&r.final_summary),
        opt(r.reason.as_deref()),
        s(&r.provider),
        opt(r.model.as_deref()),
        s(&r.catalog_version),
        num(r.assignment_version),
        strs(&r.touched_files),
        list(
            r.tool_trace
                .iter()
                .map(|t| list([s(&t.tool_name), Value::Bool(t.success)])),
        ),
        r.usage.as_ref().map_or(Value::Null, |u| {
            obj([
                ("inputTokens", num(u.input_tokens)),
                ("outputTokens", num(u.output_tokens)),
                ("totalTokens", num(u.total_tokens)),
                (
                    "cacheCreationInputTokens",
                    u.cache_creation_input_tokens.map_or(Value::Undefined, num),
                ),
                (
                    "cacheReadInputTokens",
                    u.cache_read_input_tokens.map_or(Value::Undefined, num),
                ),
            ])
        }),
        r.terminal_state.as_ref().map_or(Value::Undefined, state),
        r.cancel_reason
            .as_ref()
            .map_or(Value::Null, |c| s(c.kind())),
    ])
}

/// `toWorkerRunResult(result)` as JSON.
fn worker_line(r: &AgentRunResult) -> Value {
    let w = to_worker_run_result(r);
    let row = |t: &WorkerToolTrace| {
        obj([
            ("toolName", s(&t.tool_name)),
            ("success", Value::Bool(t.success)),
            ("summary", js(&t.summary)),
            ("timestamp", num(t.timestamp)),
        ])
    };
    obj([
        ("status", s(w.status.as_str())),
        ("finalSummary", js(&w.final_summary)),
        ("visibleResponse", js(&w.visible_response)),
        ("provider", s(&w.provider)),
        ("model", undef(w.model.as_deref())),
        ("catalogVersion", s(&w.catalog_version)),
        ("assignmentVersion", num(w.assignment_version)),
        ("workspaceId", undef(w.workspace_id.as_deref())),
        ("touchedFiles", strs(&w.touched_files)),
        ("toolTrace", list(w.tool_trace.iter().map(row))),
        (
            "verificationResults",
            list(w.verification_results.iter().map(|v| {
                obj([
                    ("name", s(&v.name)),
                    ("status", s(v.status.as_str())),
                    ("summary", js(&v.summary)),
                ])
            })),
        ),
        (
            "reviewFindings",
            list(w.review_findings.iter().map(|v| {
                obj([
                    ("source", s(v.source.as_str())),
                    ("severity", s(v.severity.as_str())),
                    ("message", js(&v.message)),
                ])
            })),
        ),
        (
            "artifacts",
            list(w.artifacts.iter().map(|v| {
                obj([
                    ("kind", s(v.kind.as_str())),
                    ("summary", js(&v.summary)),
                    ("path", undef(v.path.as_deref())),
                ])
            })),
        ),
        ("reason", w.reason.as_ref().map_or(Value::Undefined, js)),
    ])
}

fn spin(world: &Rc<World>) {
    let w = world.clone();
    sb_rt::start(async move {
        loop {
            sb_rt::yield_now().await;
            if !w.spinning.get() || w.tick.get() >= SPIN {
                break;
            }
            w.tick.set(w.tick.get() + 1);
        }
    });
}

fn logs(mark: &str) -> Vec<String> {
    let all = get_log_ring_buffer();
    let from = all
        .iter()
        .rposition(|e| e.message == *mark)
        .map(|i| i + 1)
        .expect("the log ring lost the mark");
    all[from..]
        .iter()
        .filter(|e| matches!(e.level.name(), "info" | "warn" | "error"))
        .filter_map(|e| {
            let message = e.message.to_string_lossy();
            (message.starts_with("[v2")
                || message.starts_with("[agent-core]")
                || message.starts_with("max_tokens")
                || message.starts_with("Phase write"))
            .then(|| {
                format!(
                    "log {}|{message}|{}",
                    e.level.name(),
                    json(&Value::Object(e.meta.clone().unwrap_or_default()))
                )
            })
        })
        .collect()
}

/// Plays one recorded world; the lines of its trace.
pub async fn play(x: Value, mark: String) -> Value {
    let world = Rc::new(World {
        x,
        round: Cell::new(0),
        tick: Cell::new(0),
        spinning: Cell::new(true),
        calls: Cell::new(0.0),
        counts: RefCell::default(),
        trace: RefCell::default(),
        abort: AbortController::new(),
        clock: FakeClock::new(1000.0),
        tracker: Rc::new(IterationHealthTracker::new()),
        session: Rc::new(RefCell::new(Session::default())),
        budget: RefCell::default(),
        token: RefCell::default(),
        heard: RefCell::default(),
        listener: RefCell::default(),
        acked: Cell::new(false),
        dropped: Cell::new(0.0),
        stream_calls: Cell::new(0),
    });
    let clock: Rc<dyn Clock> = Rc::new(world.clock.clone());
    let tracker = world.tracker.clone();
    let plane = create_control_plane(ControlPlaneDeps {
        clock: clock.clone(),
        seed: world.seed(),
        create_health_core: Box::new(move || {
            Rc::new(IterationHealthCoreAdapter::new(tracker.clone(), "p"))
        }),
        learning: None,
        ring_capacity: None,
    });
    let streaming = world.clone();
    let gateway = ModelGateway::new(silent_stream_port(move |args| {
        let session: Rc<dyn Any> = args.session.clone();
        assert!(session.is::<RefCell<Session>>());
        stream_step(
            streaming.clone(),
            args.system_prompt,
            args.external_signal,
            args.tool_definitions.len(),
            args.turn_context,
            args.on_liveness,
        )
    }));
    let runner = V2AgentRunner::new(V2RunnerDeps {
        control_plane: Rc::new(Plane {
            world: world.clone(),
            plane,
            made_id: get(&world.x, "request").is_some_and(|r| get(r, "taskRunId").is_none()),
        }),
        gateway: Rc::new(gateway),
        port: Rc::new(Port(world.clone())),
        clock,
    });
    let io = Rc::new(Io {
        world: world.clone(),
        acked: Cell::new(false),
        mode: match lossy(&world.x, "mode").unwrap().as_str() {
            "interactive" => RunnerMode::Interactive,
            "background" => RunnerMode::Background,
            "worker" => RunnerMode::Worker,
            _ => RunnerMode::SupervisorNode,
        },
        signal: world.abort.signal().clone(),
    });
    let request = request_of(&world);
    if number(&world.x, "abortAt") == Some(0.0) {
        world.abort.abort(AbortReason::Aborted);
    }

    sb_rt::set_immediate().await;
    let _ = sb_log::get_logger_safe().debug(mark.as_str(), None);
    let done = Rc::new(Cell::new(false));
    let ext = flag(&world.x, "ext") == Some(true);
    spin(&world);
    let run = sb_rt::start(runner.run(request, io));
    let (finished, w) = (done.clone(), world.clone());
    run.react(move |result| {
        finished.set(true);
        match result {
            Ok(r) => {
                if ext {
                    w.push(&format!("worker {}", json(&worker_line(r))));
                }
                w.push(&format!("result {}", json(&result_line(r))));
            }
            Err(e) if e.name == "Error" => w.push(&format!("threw {}", e.message)),
            Err(e) => w.push(&format!("threw {} as {}", e.message, e.name)),
        }
    });
    loop {
        sb_rt::set_immediate().await;
        if done.get() {
            break;
        }
        world.round.set(world.round.get() + 1);
        assert!(world.round.get() <= 20_000, "the run does not end");
        world.tick.set(0);
        spin(&world);
        world.clock.advance(if world.round.get() < 400 {
            500.0
        } else {
            30_000.0
        });
    }
    world.spinning.set(false);

    let mut lines = world.trace.take();
    // As the recording does: after a failed terminal persist the turn of the settling depends on
    // how far the channel's sink had drained, which the folded acknowledgement race moves.
    let persist_fails = get(&world.x, "fail")
        .and_then(|fail| lossy(fail, "method"))
        .is_some_and(|method| method == "persistTerminal");
    // A recording whose original folds the race too keeps every turn.
    if persist_fails && flag(&world.x, "exact") != Some(true) {
        for line in &mut lines {
            if let Some((stamp, rest)) = line.split_once(' ')
                && (rest.starts_with("result ") || rest.starts_with("threw "))
                && let Some((round, _)) = stamp.split_once('.')
            {
                *line = format!("{round}.* {rest}");
                break;
            }
        }
    }
    if ext {
        lines.extend(world.heard.take().iter().map(|l| format!("io {l}")));
        lines.push("visible 0".to_owned());
    }
    let session = world.session.borrow();
    let messages = list(
        session
            .messages
            .iter()
            .map(|m| Value::Object((**m).clone())),
    );
    lines.push(format!(
        "session {}",
        json(&list([
            messages,
            session.last_input_tokens.map_or(Value::Null, num)
        ]))
    ));
    lines.extend(logs(&mark));
    list(lines.iter().map(|l| l.as_str().into()))
}
