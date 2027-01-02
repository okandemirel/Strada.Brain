//! The fixture of `orchestrator.test.ts`: its `beforeEach` orchestrator, the scripted provider,
//! the recording channel and the counting tools, and the two seam helpers that stand for the
//! deleted `runBackgroundTask` / `runWorkerTask`.
//!
//! The original mocks `strada-knowledge.js` and the logger; here the real ones run, the logger
//! writing nothing unless a binary asks for it.

#![allow(clippy::unwrap_used, dead_code)]

pub mod memory;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::rc::Rc;

use sb_agent::agents::orchestrator::{
    EngineShell, Orchestrator, OrchestratorChannel, OrchestratorOptions,
};
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agent_core::routing::routing_types::{TaskClassification, TaskType};
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, ProviderCapabilities, ProviderResponse, StopReason,
    StreamCallback, TokenUsage, ToolCall, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::agents::supervisor::supervisor_types::{WorkerRunMode, WorkerRunResult};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_core_interface::{ToolCategory, ToolMetadata, ToolRiskLevel};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelInteractive, IChannelSender, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::goals::types::GoalTree;
use sb_contracts::traits::MonitorSink;
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_engine::agent_core::runner::agent_runner::{
    AgentRunResult, IOStrategy, to_worker_run_result,
};
use sb_engine::agent_core::runner::runner_factory::select_agent_runner;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::runner::agent_runner::{AgentRunRequest, RunnerMode};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::selection::model_selector::{
    ActiveInfo, AvailableProvider, PickedProviders,
};
use sb_replay::TempDir;
use sb_rt::{AbortController, AbortSignal, Thrown};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    ProviderRouting, RoutedProvider, RoutingProviders, RoutingRequest,
};

/// Runs a case on the runtime with virtual time, as the original runs under fake timers.
///
/// The original mocks the logger, so nothing a run or a neighbouring case logs reaches the ring
/// the verifier reads. The ring here is the process's one: it is left empty.
pub fn run<F: Future<Output = ()> + 'static>(body: impl FnOnce() -> F + 'static) {
    run_at("off", body);
}

/// [`run`] for a binary with a case that logs into the ring. The first case of a process makes
/// the logger, so every case of such a binary uses this.
pub fn run_logged<F: Future<Output = ()> + 'static>(body: impl FnOnce() -> F + 'static) {
    run_at("debug", body);
}

thread_local! {
    /// Whether what this case logs reaches the ring.
    static KEEPS_LOG: Cell<bool> = const { Cell::new(false) };
}

fn run_at<F: Future<Output = ()> + 'static>(level: &str, body: impl FnOnce() -> F + 'static) {
    KEEPS_LOG.set(level != "off");
    let dir = TempDir::new().unwrap();
    sb_log::create_logger(level, &format!("{}/cases.log", dir.path())).unwrap();
    let done = Rc::new(Cell::new(false));
    let flag = done.clone();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        body().await;
        flag.set(true);
    })
    .unwrap();
    assert!(done.get(), "the case did not run to its end");
}

pub fn js(text: &str) -> JsString {
    JsString::from(text)
}

pub fn val(json: &str) -> Value {
    sb_js::json::parse(json).unwrap()
}

pub fn object(json: &str) -> Object {
    val(json).as_object().unwrap().clone()
}

// ── provider ──────────────────────────────────────────────────────────────

/// What one call was sent.
pub struct Call {
    pub streamed: bool,
    pub system: String,
    pub messages: Vec<ConversationMessage>,
    pub tools: Vec<String>,
    pub definitions: Vec<ToolDefinition>,
    pub signal: Option<AbortSignal>,
}

pub type Answer = Rc<
    dyn Fn(
        Rc<Call>,
        Option<StreamCallback>,
    ) -> LocalFuture<'static, Result<ProviderResponse, AppError>>,
>;

pub fn response(text: &str, calls: Vec<ToolCall>) -> ProviderResponse {
    ProviderResponse {
        text: js(text),
        stop_reason: if calls.is_empty() {
            StopReason::EndTurn
        } else {
            StopReason::ToolUse
        },
        tool_calls: calls,
        usage: Some(TokenUsage {
            input_tokens: 10.0,
            output_tokens: 20.0,
            total_tokens: 30.0,
            ..Default::default()
        }),
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

/// [`response`] with this usage.
pub fn response_using(
    text: &str,
    calls: Vec<ToolCall>,
    input: f64,
    output: f64,
) -> ProviderResponse {
    let mut answer = response(text, calls);
    answer.usage = Some(TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: input + output,
        ..Default::default()
    });
    answer
}

/// `{ id, name, input }`.
pub fn call(id: &str, name: &str, input: &str) -> ToolCall {
    ToolCall {
        id: Value::from(id),
        name: name.to_owned(),
        input: val(input),
        provider_metadata: None,
    }
}

pub fn answers(response: ProviderResponse) -> Answer {
    Rc::new(move |_, _| {
        let response = response.clone();
        Box::pin(async move { Ok(response) })
    })
}

/// `{ text, toolCalls: [], stopReason: "end_turn" }`.
pub fn says(text: &str) -> Answer {
    answers(response(text, Vec::new()))
}

pub fn uses(text: &str, calls: Vec<ToolCall>) -> Answer {
    answers(response(text, calls))
}

pub fn fails(message: &str) -> Answer {
    let message = message.to_owned();
    Rc::new(move |_, _| {
        let error = AppError::new(message.as_str());
        Box::pin(async move { Err(error) })
    })
}

/// A call that never settles.
pub fn hangs() -> Answer {
    Rc::new(|_, _| Box::pin(std::future::pending()))
}

pub fn computed(f: impl Fn(&Call) -> ProviderResponse + 'static) -> Answer {
    Rc::new(move |call, _| {
        let response = f(&call);
        Box::pin(async move { Ok(response) })
    })
}

pub struct Provider {
    pub name: String,
    pub streaming: Cell<bool>,
    pub vision: Cell<bool>,
    once: RefCell<VecDeque<Answer>>,
    fallback: RefCell<Answer>,
    once_stream: RefCell<VecDeque<Answer>>,
    stream: RefCell<Option<Answer>>,
    pub calls: RefCell<Vec<Rc<Call>>>,
}

impl Provider {
    pub fn new(name: &str, reply: &str) -> Rc<Self> {
        Rc::new(Self {
            name: name.to_owned(),
            streaming: Cell::new(false),
            vision: Cell::new(false),
            once: RefCell::default(),
            fallback: RefCell::new(says(reply)),
            once_stream: RefCell::default(),
            stream: RefCell::default(),
            calls: RefCell::default(),
        })
    }

    /// `createMockProvider()`.
    pub fn mock() -> Rc<Self> {
        Self::new("mock", "Hello!")
    }

    /// `createNamedProvider(name)`.
    pub fn named(name: &str) -> Rc<Self> {
        Self::new(name, &format!("{name} response"))
    }

    /// `mockResolvedValueOnce` / `mockImplementationOnce` of `chat`.
    pub fn once(&self, answer: Answer) -> &Self {
        self.once.borrow_mut().push_back(answer);
        self
    }

    /// `mockResolvedValue` / `mockImplementation` of `chat`.
    pub fn always(&self, answer: Answer) -> &Self {
        *self.fallback.borrow_mut() = answer;
        self
    }

    pub fn once_stream(&self, answer: Answer) -> &Self {
        self.streaming.set(true);
        self.once_stream.borrow_mut().push_back(answer);
        self
    }

    pub fn always_stream(&self, answer: Answer) -> &Self {
        self.streaming.set(true);
        *self.stream.borrow_mut() = Some(answer);
        self
    }

    /// The `chat` calls, without the streamed ones.
    pub fn chats(&self) -> Vec<Rc<Call>> {
        let calls = self.calls.borrow();
        calls.iter().filter(|c| !c.streamed).cloned().collect()
    }

    pub fn streams(&self) -> Vec<Rc<Call>> {
        let calls = self.calls.borrow();
        calls.iter().filter(|c| c.streamed).cloned().collect()
    }

    pub fn chat_count(&self) -> usize {
        self.chats().len()
    }

    /// `chat.mock.calls[n]`.
    pub fn chat_call(&self, n: usize) -> Rc<Call> {
        let calls = self.chats();
        assert!(n < calls.len(), "only {} chat calls", calls.len());
        calls[n].clone()
    }

    fn record(
        &self,
        streamed: bool,
        system: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Rc<Call> {
        let call = Rc::new(Call {
            streamed,
            system: system.to_string_lossy(),
            messages,
            tools: tools.iter().map(|t| t.name.clone()).collect(),
            definitions: tools,
            signal: options.and_then(|o| o.signal),
        });
        self.calls.borrow_mut().push(call.clone());
        call
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Provider {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            streaming: self.streaming.get(),
            structured_streaming: false,
            tool_calling: true,
            vision: self.vision.get(),
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }
    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        self.streaming
            .get()
            .then_some(self as Rc<dyn IStreamingProvider>)
    }
    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let call = self.record(false, system_prompt, messages, tools, options);
        let next = self.once.borrow_mut().pop_front();
        let answer = next.unwrap_or_else(|| self.fallback.borrow().clone());
        answer(call, None).await
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Provider {
    async fn chat_stream(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let call = self.record(true, system_prompt, messages, tools, options);
        let next = self.once_stream.borrow_mut().pop_front();
        let answer = next.or_else(|| self.stream.borrow().clone());
        answer.expect("no stream answer")(call, Some(on_chunk)).await
    }
}

// ── provider manager ──────────────────────────────────────────────────────

pub struct Manager {
    pub primary: RefCell<Rc<Provider>>,
    pub by_name: RefCell<HashMap<String, Rc<Provider>>>,
    pub available: RefCell<Vec<AvailableProvider>>,
    pub active: RefCell<(String, String)>,
    /// `getActiveInfo` answers of particular identity keys.
    pub active_by_key: RefCell<HashMap<String, (String, String)>>,
    pub asked_active: RefCell<Vec<String>>,
    pub capabilities: RefCell<Option<ProviderCapabilities>>,
    /// Whether it has `getPrimaryProviderByName`.
    pub primary_by_name: Cell<bool>,
    /// `getProviderByName` answers the primary provider whatever the name.
    pub any_name: Cell<bool>,
}

impl Manager {
    pub fn new(primary: Rc<Provider>) -> Rc<Self> {
        Rc::new(Self {
            primary: RefCell::new(primary),
            by_name: RefCell::default(),
            available: RefCell::default(),
            active: RefCell::new(("mock".to_owned(), "default".to_owned())),
            active_by_key: RefCell::default(),
            asked_active: RefCell::default(),
            capabilities: RefCell::default(),
            primary_by_name: Cell::new(false),
            any_name: Cell::new(false),
        })
    }

    pub fn add(&self, provider: Rc<Provider>, model: &str) {
        self.available.borrow_mut().push(AvailableProvider {
            name: provider.name.clone(),
            default_model: Some(model.to_owned()),
        });
        let name = provider.name.clone();
        self.by_name.borrow_mut().insert(name, provider);
    }
}

impl PickedProviders for Manager {
    fn get_active_info(&self, key: &str) -> Result<Option<ActiveInfo>, AppError> {
        self.asked_active.borrow_mut().push(key.to_owned());
        let by_key = self.active_by_key.borrow().get(key).cloned();
        let (name, model) = by_key.unwrap_or_else(|| self.active.borrow().clone());
        Ok(Some(ActiveInfo {
            provider_name: Some(name),
            model: Some(model),
            selection_mode: None,
        }))
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(self.available.borrow().clone())
    }
}

impl EngineProviderManager for Manager {}

impl RoutingProviders for Manager {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(self.primary.borrow().clone())
    }
    fn get_provider_by_name(
        &self,
        name: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        if self.any_name.get() {
            return Ok(Some(self.primary.borrow().clone()));
        }
        let found = self.by_name.borrow().get(name).cloned();
        Ok(found.map(|p| p as Rc<dyn IAIProvider>))
    }
    fn get_primary_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        if !self.primary_by_name.get() {
            return Ok(None);
        }
        self.get_provider_by_name(name, model)
    }
    fn get_provider_capabilities(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Result<Option<ProviderCapabilities>, AppError> {
        Ok(self.capabilities.borrow().clone())
    }
}

// ── monitor ───────────────────────────────────────────────────────────────

/// The calls of a monitor lifecycle: method, conversation scope, the message or the failed
/// flag, and the monitor scope.
#[derive(Default)]
pub struct Monitor(pub RefCell<Vec<MonitorCall>>);

/// One recorded call of the monitor.
pub type MonitorCall = (&'static str, String, String, Option<String>);

impl Monitor {
    pub fn of(&self, method: &str) -> Vec<(String, String, Option<String>)> {
        let calls = self.0.borrow();
        calls
            .iter()
            .filter(|c| c.0 == method)
            .map(|c| (c.1.clone(), c.2.clone(), c.3.clone()))
            .collect()
    }

    fn note(
        &self,
        method: &'static str,
        scope: String,
        what: String,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.0.borrow_mut().push((method, scope, what, monitor));
        Ok(())
    }
}

fn flag(failed: Option<bool>) -> String {
    failed.map_or_else(|| "undefined".to_owned(), |f| f.to_string())
}

impl MonitorSink for Monitor {
    fn request_start(
        &self,
        scope: String,
        message: sb_js::JsString,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.note("requestStart", scope, message.to_string_lossy(), monitor)
    }
    fn join_episode(
        &self,
        scope: String,
        message: sb_js::JsString,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.note("joinEpisode", scope, message.to_string_lossy(), monitor)
    }
    fn goal_decomposed(
        &self,
        scope: String,
        _: GoalTree,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.note("goalDecomposed", scope, String::new(), monitor)
    }
    fn goal_restructured(
        &self,
        scope: String,
        _: GoalTree,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.note("goalRestructured", scope, String::new(), monitor)
    }
    fn request_end(
        &self,
        scope: String,
        failed: Option<bool>,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.note("requestEnd", scope, flag(failed), monitor)
    }
    fn join_episode_end(
        &self,
        scope: String,
        failed: Option<bool>,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.note("joinEpisodeEnd", scope, flag(failed), monitor)
    }
    fn step_batch(
        &self,
        _: String,
        _: f64,
        _: String,
        _: Option<String>,
        _: Option<bool>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

// ── channel ───────────────────────────────────────────────────────────────

pub struct Chan {
    /// `(chatId, text)` of each `sendText`.
    pub texts: RefCell<Vec<(String, String)>>,
    pub markdowns: RefCell<Vec<(String, String)>>,
    pub confirmations: RefCell<Vec<ConfirmationRequest>>,
    pub answer: RefCell<String>,
    /// Answers given before `answer`, one confirmation each.
    pub answers_once: RefCell<VecDeque<String>>,
}

impl Chan {
    pub fn new() -> Rc<Self> {
        Rc::new(Self {
            texts: RefCell::default(),
            markdowns: RefCell::default(),
            confirmations: RefCell::default(),
            answer: RefCell::new("Yes".to_owned()),
            answers_once: RefCell::default(),
        })
    }

    /// Everything sent to the chat, markdown first.
    pub fn said(&self) -> Vec<String> {
        let mut all: Vec<String> = self
            .markdowns
            .borrow()
            .iter()
            .map(|m| m.1.clone())
            .collect();
        all.extend(self.texts.borrow().iter().map(|m| m.1.clone()));
        all
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Chan {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        let line = (chat_id.to_owned(), text.to_string_lossy());
        self.texts.borrow_mut().push(line);
        Ok(())
    }
    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        let line = (chat_id.to_owned(), markdown.to_string_lossy());
        self.markdowns.borrow_mut().push(line);
        Ok(())
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Chan {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        self.confirmations.borrow_mut().push(req);
        let next = self.answers_once.borrow_mut().pop_front();
        Ok(js(&next.unwrap_or_else(|| self.answer.borrow().clone())))
    }
}

impl Channel for Chan {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

// ── the routed seats ──────────────────────────────────────────────────────

/// The original's fake router: by phase first, then by task type.
pub struct Routes {
    /// Whether it answers `executor` for the executing phase before it looks at the task.
    pub executing: bool,
}

impl ProviderRouting for Routes {
    fn resolve(
        &self,
        task: TaskClassification,
        phase: Option<&str>,
        _: RoutingRequest<'_>,
    ) -> Result<RoutedProvider, AppError> {
        let (provider, reason) = if self.executing && phase == Some("executing") {
            ("executor", "execution fit")
        } else if phase == Some("reflecting") || task.r#type == TaskType::CodeReview {
            ("reviewer", "review fit")
        } else if task.r#type == TaskType::Planning {
            ("planner", "planning fit")
        } else if task.r#type == TaskType::SimpleQuestion {
            ("synth", "synthesis fit")
        } else {
            ("executor", "execution fit")
        };
        Ok(RoutedProvider {
            provider: provider.to_owned(),
            reason: reason.to_owned(),
            model: None,
            assignment_version: None,
        })
    }
}

/// Four named providers behind the fake router; the identity's own is the executor.
pub struct Seats {
    pub fx: Fixture,
    pub planner: Rc<Provider>,
    pub executor: Rc<Provider>,
    pub reviewer: Rc<Provider>,
    pub synth: Rc<Provider>,
    routes_executing: bool,
}

impl Seats {
    pub fn new(routes_executing: bool) -> Self {
        let fx = Fixture::new();
        let planner = Provider::named("planner");
        let executor = Provider::named("executor");
        let reviewer = Provider::named("reviewer");
        let synth = Provider::named("synth");
        for seat in [&planner, &executor, &reviewer, &synth] {
            fx.manager.add(seat.clone(), "default");
        }
        *fx.manager.primary.borrow_mut() = executor.clone();
        *fx.manager.active.borrow_mut() = ("executor".to_owned(), "default".to_owned());
        Self {
            fx,
            planner,
            executor,
            reviewer,
            synth,
            routes_executing,
        }
    }

    pub fn orch(&self) -> Rc<Orchestrator> {
        let mut options = self.fx.options();
        options.test_hooks.provider_routing = Some(Rc::new(Routes {
            executing: self.routes_executing,
        }));
        Orchestrator::new(options).unwrap()
    }
}

// ── tools ─────────────────────────────────────────────────────────────────

pub type Effect = Rc<dyn Fn(&Object, &ToolContext) -> Result<ToolExecutionResult, AppError>>;

pub fn result(content: &str) -> ToolExecutionResult {
    ToolExecutionResult {
        content: js(content),
        is_error: None,
        metadata: None,
    }
}

pub fn metadata(name: &str, read_only: bool) -> ToolMetadata {
    ToolMetadata {
        name: name.to_owned(),
        description: format!("Mock {name} tool"),
        category: ToolCategory::File,
        risk_level: ToolRiskLevel::Safe,
        is_read_only: read_only,
        requires_confirmation: false,
        examples: None,
        version: None,
        author: None,
        dependencies: None,
        tags: None,
    }
}

/// `createMockTool(name)`.
pub struct MockTool {
    pub name: String,
    pub description: String,
    /// The input and the context of each run.
    pub calls: RefCell<Vec<(Object, ToolContext)>>,
    effect: RefCell<Effect>,
    once: RefCell<VecDeque<Effect>>,
    pub metadata: Option<ToolMetadata>,
}

impl MockTool {
    fn build(name: &str, metadata: Option<ToolMetadata>) -> Rc<Self> {
        let content = format!("{name} result");
        Rc::new(Self {
            name: name.to_owned(),
            description: format!("Mock {name} tool"),
            calls: RefCell::default(),
            effect: RefCell::new(Rc::new(move |_, _| Ok(result(&content)))),
            once: RefCell::default(),
            metadata,
        })
    }

    pub fn new(name: &str) -> Rc<Self> {
        Self::build(name, None)
    }

    pub fn with(name: &str, metadata: ToolMetadata) -> Rc<Self> {
        Self::build(name, Some(metadata))
    }

    pub fn with_metadata(name: &str, read_only: bool) -> Rc<Self> {
        Self::build(name, Some(metadata(name, read_only)))
    }

    pub fn always(&self, effect: Effect) {
        *self.effect.borrow_mut() = effect;
    }

    pub fn once(&self, effect: Effect) {
        self.once.borrow_mut().push_back(effect);
    }

    pub fn returns(&self, content: &str) {
        let content = content.to_owned();
        self.always(Rc::new(move |_, _| Ok(result(&content))));
    }

    pub fn count(&self) -> usize {
        self.calls.borrow().len()
    }

    pub fn input(&self, n: usize) -> Value {
        Value::Object(self.calls.borrow()[n].0.clone())
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for MockTool {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn description(&self) -> String {
        self.description.clone()
    }
    fn input_schema(&self) -> Object {
        object(r#"{"type":"object","properties":{}}"#)
    }
    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let next = self.once.borrow_mut().pop_front();
        let effect = next.unwrap_or_else(|| self.effect.borrow().clone());
        let outcome = effect(&input, &context);
        self.calls.borrow_mut().push((input, context));
        outcome
    }
}

impl ITool for MockTool {
    fn metadata(&self) -> Option<ToolMetadata> {
        self.metadata.clone()
    }
}

// ── the default orchestrator ──────────────────────────────────────────────

/// The `beforeEach` of the original.
pub struct Fixture {
    /// Stands for `/tmp/test-project`: it has the `.sln` the Editor generates.
    pub project: TempDir,
    pub provider: Rc<Provider>,
    pub manager: Rc<Manager>,
    pub channel: Rc<Chan>,
    pub read: Rc<MockTool>,
    pub write: Rc<MockTool>,
    pub health: ProviderHealthRegistry,
}

impl Fixture {
    pub fn new() -> Self {
        let project = TempDir::new().unwrap();
        std::fs::write(format!("{}/TestProject.sln", project.path()), "").unwrap();
        let provider = Provider::mock();
        Self {
            manager: Manager::new(provider.clone()),
            provider,
            project,
            channel: Chan::new(),
            read: MockTool::new("file_read"),
            write: MockTool::new("file_write"),
            health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
        }
    }

    pub fn path(&self) -> String {
        self.project.path().to_owned()
    }

    pub fn options(&self) -> OrchestratorOptions {
        let tools: Vec<Rc<dyn ITool>> = vec![self.read.clone(), self.write.clone()];
        self.options_with(tools)
    }

    pub fn options_with(&self, tools: Vec<Rc<dyn ITool>>) -> OrchestratorOptions {
        let channel: Rc<dyn OrchestratorChannel> = self.channel.clone();
        let mut options = OrchestratorOptions::new(
            self.manager.clone(),
            tools,
            channel,
            self.path(),
            self.health.clone(),
        );
        options.read_only = false;
        options.require_confirmation = true;
        options.env = Some(std::rc::Rc::new(sb_log::runtime_paths::Env::from(
            sb_replay::tool_failure_env(),
        )));
        // The mock provider has no `chatStream`: a call's stream throws and `chat()` answers, as
        // in the original. That logs an error, which a run would read back from the ring, so
        // where the ring is kept the call goes to `chat()` at once.
        if KEEPS_LOG.get() {
            options.streaming_enabled = Some(false);
        }
        options
    }

    pub fn orch(&self) -> Rc<Orchestrator> {
        Orchestrator::new(self.options()).unwrap()
    }
}

pub fn message(chat_id: &str, text: &str) -> IncomingMessage {
    IncomingMessage {
        channel_type: ChannelType::Cli,
        chat_id: chat_id.to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: "user1".to_owned(),
        text: js(text),
        attachments: None,
        reply_to: None,
        reply_token: None,
        timestamp: sb_rt::date_now(),
    }
}

/// `orch.handleMessage(..)` awaited to its end.
pub async fn say(orch: &Rc<Orchestrator>, chat_id: &str, text: &str) {
    orch.handle_message(message(chat_id, text)).await.unwrap();
}

// ── what a call was sent ──────────────────────────────────────────────────

pub fn text_of_content(content: &UserContent) -> String {
    match content {
        UserContent::Text(text) => text.to_string_lossy(),
        UserContent::Blocks(blocks) => blocks
            .iter()
            .map(|b| match b {
                MessageContent::Text { text } => text.to_string_lossy(),
                _ => String::new(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// The text of a message, whoever said it.
pub fn text_of(message: &ConversationMessage) -> String {
    match message {
        ConversationMessage::User(user) => text_of_content(&user.content),
        ConversationMessage::Assistant(assistant) => assistant.content.to_string_lossy(),
    }
}

pub fn turn_context_of(call: &Call) -> String {
    call.messages.last().map(text_of).unwrap_or_default()
}

/// `JSON.stringify(messages)`, near enough for substring assertions.
pub fn all_text(call: &Call) -> String {
    call.messages
        .iter()
        .flat_map(|m| {
            let mut parts = vec![text_of(m)];
            if let ConversationMessage::User(user) = m
                && let UserContent::Blocks(blocks) = &user.content
            {
                for block in blocks {
                    if let MessageContent::ToolResult { content, .. } = block {
                        parts.push(content.to_string_lossy());
                    }
                }
            }
            parts
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `(tool_use_id, content, is_error)`.
pub type ResultBlock = (String, String, Option<bool>);

fn results_of(message: &ConversationMessage) -> Vec<ResultBlock> {
    let ConversationMessage::User(user) = message else {
        return Vec::new();
    };
    let UserContent::Blocks(blocks) = &user.content else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter_map(|b| match b {
            MessageContent::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => Some((
                tool_use_id.as_str().map(|s| s.to_string_lossy()).unwrap(),
                content.to_string_lossy(),
                *is_error,
            )),
            _ => None,
        })
        .collect()
}

/// `getToolResultBlock`: the first `tool_result` of the first user message holding blocks.
pub fn tool_result_block(call: &Call) -> Option<ResultBlock> {
    let with_blocks = call.messages.iter().find(|m| {
        matches!(m, ConversationMessage::User(u) if matches!(u.content, UserContent::Blocks(_)))
    })?;
    results_of(with_blocks).into_iter().next()
}

/// `getToolResultContents`.
pub fn tool_result_contents(call: &Call) -> Vec<String> {
    call.messages
        .iter()
        .flat_map(results_of)
        .map(|r| r.1)
        .collect()
}

// ── the seam helpers ──────────────────────────────────────────────────────

#[derive(Default)]
pub struct Background {
    pub chat_id: String,
    pub channel_type: Option<String>,
    pub task_run_id: Option<String>,
    pub conversation_id: Option<String>,
    pub user_id: Option<String>,
    pub assigned_provider: Option<String>,
    pub assigned_model: Option<String>,
    pub attachments: Option<Vec<sb_contracts::channels::channel_messages_interface::Attachment>>,
    pub user_content: Option<UserContent>,
    pub on_usage: Option<sb_contracts::agents::supervisor::supervisor_types::OnWorkerUsage>,
    pub workspace_lease:
        Option<Rc<dyn sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease>>,
    pub workspace_lease_retained: Option<bool>,
    pub goal_context: Option<sb_contracts::tasks::types::GoalContext>,
    pub monitor_scope: Option<String>,
    /// `mode`: `Some("delegated")` runs as a supervisor node.
    pub mode: Option<String>,
    pub parent_metric_id: Option<String>,
    pub supervisor_mode: Option<sb_contracts::tasks::types::SupervisorMode>,
    pub signal: Option<AbortSignal>,
    /// The kinds of the events the run reported.
    pub events: Rc<RefCell<Vec<ProgressInput>>>,
}

pub fn chat(chat_id: &str) -> Background {
    Background {
        chat_id: chat_id.to_owned(),
        ..Background::default()
    }
}

struct Io {
    mode: RunnerMode,
    signal: AbortSignal,
    events: Rc<RefCell<Vec<ProgressInput>>>,
}

impl IOStrategy for Io {
    fn mode(&self) -> RunnerMode {
        self.mode
    }
    fn on_event(&self, event: ProgressInput) -> Result<(), Thrown> {
        self.events.borrow_mut().push(event);
        Ok(())
    }
    fn deliver_final(&self, _: &JsString, _: &AgentState) -> Result<(), Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        self.signal.clone()
    }
}

async fn runner_run(
    orch: &Rc<Orchestrator>,
    prompt: &str,
    options: Background,
    mode: RunnerMode,
    worker_mode: Option<WorkerRunMode>,
) -> Result<AgentRunResult, AppError> {
    let runner = select_agent_runner(&EngineShell(orch.clone()), mode).unwrap();
    let never = AbortController::new();
    let io = Rc::new(Io {
        mode,
        signal: options.signal.unwrap_or_else(|| never.signal().clone()),
        events: options.events,
    });
    let request = AgentRunRequest {
        prompt: js(prompt),
        chat_id: options.chat_id,
        channel_type: options.channel_type.unwrap_or_else(|| "cli".to_owned()),
        conversation_id: options.conversation_id,
        user_id: options.user_id,
        instinct_owner: None,
        task_run_id: options.task_run_id,
        attachments: options.attachments,
        user_content: options.user_content.map(Some),
        assigned_provider: options.assigned_provider,
        assigned_model: options.assigned_model,
        parent_metric_id: options.parent_metric_id,
        workspace_lease: options.workspace_lease,
        workspace_lease_retained: options.workspace_lease_retained,
        workspace_policy: None,
        supervisor_mode: options.supervisor_mode,
        goal_context: options.goal_context,
        monitor_scope: options.monitor_scope,
        worker_mode,
        on_usage: options.on_usage,
        interactive_session: None,
        max_epochs: None,
        parent_clock_view: None,
        child_budget: None,
    };
    runner.run(request, io).await
}

/// `runBackgroundTask`: the run's final text, or what it threw.
pub async fn try_background(
    orch: &Rc<Orchestrator>,
    prompt: &str,
    options: Background,
) -> Result<String, AppError> {
    let result = runner_run(orch, prompt, options, RunnerMode::Worker, None).await?;
    Ok(result.final_text.to_string_lossy())
}

pub async fn background(orch: &Rc<Orchestrator>, prompt: &str, options: Background) -> String {
    try_background(orch, prompt, options).await.unwrap()
}

/// `runWorkerTask`.
pub async fn worker(orch: &Rc<Orchestrator>, prompt: &str, options: Background) -> WorkerRunResult {
    let (mode, worker_mode) = match options.mode.as_deref() {
        Some("delegated") => (RunnerMode::SupervisorNode, WorkerRunMode::Delegated),
        _ => (RunnerMode::Worker, WorkerRunMode::Background),
    };
    let result = runner_run(orch, prompt, options, mode, Some(worker_mode))
        .await
        .unwrap();
    to_worker_run_result(&result)
}
