//! What the ported turn tests of `orchestrator-*.test.ts` stand an orchestrator on: a scripted
//! provider, a channel that keeps what it was sent, tools that keep their runs.

#![allow(clippy::unwrap_used, clippy::unimplemented, dead_code)]

use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;

use sb_agent::agents::orchestrator::{
    EngineShell, Orchestrator, OrchestratorChannel, OrchestratorOptions,
};
use sb_contracts::AppError;
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, ProviderCapabilities, ProviderResponse, StopReason,
    StreamCallback, TokenUsage, ToolCall, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolCategory, ToolContext, ToolExecutionResult, ToolMetadata, ToolRiskLevel,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelInteractive, IChannelSender, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_engine::agent_core::runner::agent_runner::{AgentRunResult, IOStrategy};
use sb_engine::agent_core::runner::runner_factory::select_agent_runner;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::runner::agent_runner::{AgentRunRequest, RunnerMode};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, PickedProviders};
use sb_replay::TempDir;
use sb_rt::{AbortController, AbortSignal, Thrown};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;

/// Makes the process's logger, once.
pub fn init_log() {
    static DIR: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| TempDir::new().unwrap());
    sb_log::create_logger("debug", &format!("{}/ag2.log", dir.path())).unwrap();
}

/// One test's loop, on real time. One test at a time: the verifier reads the process's log
/// ring, where another test's errors would count against this run.
pub fn run<T: Clone + 'static>(test: impl Future<Output = T> + 'static) -> T {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    init_log();
    sb_rt::run(test).unwrap()
}

/// The log lines written so far that carry this message.
pub fn logged(message: &str) -> Vec<Object> {
    sb_log::get_log_ring_buffer()
        .iter()
        .filter(|entry| entry.message.to_string_lossy() == message)
        .map(|entry| entry.meta.clone().unwrap_or_default())
        .collect()
}

pub fn js(text: &str) -> JsString {
    JsString::from(text)
}

pub fn object(entries: &[(&str, &str)]) -> Value {
    let mut object = Object::new();
    for (key, value) in entries {
        object.insert(*key, Value::from(*value));
    }
    Value::Object(object)
}

/// `toolResponse(text)` with no tool.
pub fn text_reply(text: &str) -> ProviderResponse {
    ProviderResponse {
        text: js(text),
        tool_calls: Vec::new(),
        stop_reason: StopReason::EndTurn,
        usage: Some(TokenUsage {
            input_tokens: 10.0,
            output_tokens: 10.0,
            total_tokens: 20.0,
            ..Default::default()
        }),
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

pub fn call(id: &str, name: &str, input: Value) -> ToolCall {
    ToolCall {
        id: Value::from(id),
        name: name.to_owned(),
        input,
        provider_metadata: None,
    }
}

pub fn calls_reply(text: &str, calls: Vec<ToolCall>) -> ProviderResponse {
    ProviderResponse {
        tool_calls: calls,
        stop_reason: StopReason::ToolUse,
        ..text_reply(text)
    }
}

/// `toolResponse(text, toolName)`, the call's input `{ path: "test.cs" }`.
pub fn tool_reply(text: &str, tool: &str) -> ProviderResponse {
    thread_local! {
        static NEXT: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }
    NEXT.set(NEXT.get() + 1);
    let id = format!("tc-{}", NEXT.get());
    calls_reply(text, vec![call(&id, tool, object(&[("path", "test.cs")]))])
}

/// `approvalResponse()`: the completion review's approval.
pub fn approval() -> ProviderResponse {
    text_reply(
        r#"{"decision":"approve","summary":"Task completed cleanly.","closureStatus":"verified","openInvestigations":[],"findings":[],"requiredActions":[],"reviews":{"security":"not_applicable","code":"clean","simplify":"clean"},"logStatus":"clean"}"#,
    )
}

/// What one call of the provider was sent.
#[derive(Clone)]
pub struct Asked {
    pub streamed: bool,
    pub system: String,
    pub messages: Vec<ConversationMessage>,
    pub tools: Vec<String>,
    pub signal: Option<AbortSignal>,
}

/// A provider's answer; `None` never answers.
pub type Script = Box<dyn FnMut(&Asked) -> Option<Result<ProviderResponse, AppError>>>;

pub struct Model {
    pub name: String,
    pub streaming: bool,
    pub asked: RefCell<Vec<Asked>>,
    pub vision: std::cell::Cell<bool>,
    pub chat: RefCell<Script>,
    pub stream: RefCell<Script>,
}

/// Answers from the queue, then with `after`; without one, as `createMockProvider` does.
pub fn queued(replies: Vec<ProviderResponse>, after: Option<ProviderResponse>) -> Script {
    let mut replies: std::collections::VecDeque<_> = replies.into();
    Box::new(move |_| {
        Some(
            replies
                .pop_front()
                .or_else(|| after.clone())
                .map_or_else(|| Ok(text_reply("Hello!")), Ok),
        )
    })
}

pub fn always(reply: ProviderResponse) -> Script {
    Box::new(move |_| Some(Ok(reply.clone())))
}

pub fn failing(message: &'static str) -> Script {
    Box::new(move |_| Some(Err(AppError::new(message))))
}

impl Model {
    pub fn named(name: &str, streaming: bool, chat: Script, stream: Script) -> Rc<Self> {
        Rc::new(Self {
            name: name.to_owned(),
            streaming,
            asked: RefCell::default(),
            vision: std::cell::Cell::new(false),
            chat: RefCell::new(chat),
            stream: RefCell::new(stream),
        })
    }

    /// A provider without streaming.
    pub fn new(chat: Script) -> Rc<Self> {
        Self::named("mock", false, chat, failing("no stream"))
    }

    pub fn calls(&self) -> usize {
        self.asked.borrow().len()
    }

    pub fn streamed(&self) -> usize {
        self.asked.borrow().iter().filter(|a| a.streamed).count()
    }

    pub fn chatted(&self) -> usize {
        self.calls() - self.streamed()
    }

    fn record(
        &self,
        streamed: bool,
        system: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Asked {
        let asked = Asked {
            streamed,
            system: system.to_string_lossy(),
            messages,
            tools: tools.into_iter().map(|t| t.name).collect(),
            signal: options.and_then(|o| o.signal),
        };
        self.asked.borrow_mut().push(asked.clone());
        asked
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Model {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            streaming: self.streaming,
            structured_streaming: false,
            tool_calling: true,
            vision: self.vision.get(),
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }
    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        self.streaming.then_some(self as Rc<dyn IStreamingProvider>)
    }
    async fn chat(
        &self,
        system: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let asked = self.record(false, system, messages, tools, options);
        let reply = (self.chat.borrow_mut())(&asked);
        match reply {
            Some(reply) => reply,
            None => std::future::pending().await,
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Model {
    async fn chat_stream(
        &self,
        system: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let asked = self.record(true, system, messages, tools, options);
        let reply = (self.stream.borrow_mut())(&asked);
        match reply {
            Some(reply) => {
                if let Ok(response) = &reply
                    && !response.text.units().is_empty()
                {
                    on_chunk(response.text.clone());
                }
                reply
            }
            None => std::future::pending().await,
        }
    }
}

/// The provider manager: one provider, "mock" and "default".
pub struct Manager(pub Rc<Model>);

impl PickedProviders for Manager {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some(self.0.name.clone()),
            model: Some("default".to_owned()),
            selection_mode: None,
        }))
    }
}

impl EngineProviderManager for Manager {}

impl RoutingProviders for Manager {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(self.0.clone())
    }
    fn get_provider_by_name(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(self.0.clone()))
    }
}

/// The channel: what it was sent, and "Yes" to every question.
#[derive(Default)]
pub struct Chan {
    pub markdown: RefCell<Vec<(String, String)>>,
    pub text: RefCell<Vec<(String, String)>>,
}

impl Chan {
    /// The markdown sent to one chat.
    pub fn to(&self, chat: &str) -> Vec<String> {
        self.markdown
            .borrow()
            .iter()
            .filter(|(c, _)| c == chat)
            .map(|(_, text)| text.clone())
            .collect()
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Chan {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.text
            .borrow_mut()
            .push((chat_id.to_owned(), text.to_string_lossy()));
        Ok(())
    }
    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.markdown
            .borrow_mut()
            .push((chat_id.to_owned(), markdown.to_string_lossy()));
        Ok(())
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Chan {
    async fn request_confirmation(&self, _: ConfirmationRequest) -> Result<JsString, AppError> {
        Ok(js("Yes"))
    }
}

impl Channel for Chan {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

/// A tool that answers `content` and keeps its inputs.
pub struct Mock {
    pub name: String,
    pub content: String,
    /// What the tool declares of itself; `None` declares nothing.
    pub read_only: Option<bool>,
    pub throws: Option<String>,
    pub runs: RefCell<Vec<Object>>,
    /// The project path of each run's context.
    pub projects: RefCell<Vec<String>>,
}

impl Mock {
    pub fn answering(name: &str, content: &str, read_only: Option<bool>) -> Rc<Self> {
        Rc::new(Self {
            name: name.to_owned(),
            content: content.to_owned(),
            read_only,
            throws: None,
            runs: RefCell::default(),
            projects: RefCell::default(),
        })
    }

    /// `createMockTool(name)`.
    pub fn new(name: &str) -> Rc<Self> {
        Self::answering(name, &format!("{name} result"), None)
    }

    pub fn run_count(&self) -> usize {
        self.runs.borrow().len()
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Mock {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn description(&self) -> String {
        format!("Mock {} tool", self.name)
    }
    fn input_schema(&self) -> Object {
        let mut schema = Object::new();
        schema.insert("type", Value::from("object"));
        schema.insert("properties", Value::Object(Object::new()));
        schema
    }
    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.runs.borrow_mut().push(input);
        self.projects.borrow_mut().push(context.project_path);
        if let Some(message) = &self.throws {
            return Err(AppError::new(message.as_str()));
        }
        Ok(ToolExecutionResult {
            content: js(&self.content),
            is_error: None,
            metadata: None,
        })
    }
}

impl ITool for Mock {
    fn metadata(&self) -> Option<ToolMetadata> {
        self.read_only.map(|read_only| ToolMetadata {
            name: self.name.clone(),
            description: self.name.clone(),
            category: ToolCategory::File,
            risk_level: ToolRiskLevel::Safe,
            is_read_only: read_only,
            requires_confirmation: false,
            examples: None,
            version: None,
            author: None,
            dependencies: None,
            tags: None,
        })
    }
}

pub fn health() -> ProviderHealthRegistry {
    ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default())
}

/// The options the tests share: writes allowed, no confirmation.
pub fn options(
    model: &Rc<Model>,
    tools: Vec<Rc<dyn ITool>>,
    channel: &Rc<Chan>,
    project: &str,
) -> OrchestratorOptions {
    let channel: Rc<dyn OrchestratorChannel> = channel.clone();
    let mut options = OrchestratorOptions::new(
        Rc::new(Manager(model.clone())),
        tools,
        channel,
        project.to_owned(),
        health(),
    );
    options.read_only = false;
    options.require_confirmation = false;
    // The originals mock the logger. Here the stream a chat-only provider lacks would leave a
    // real error line that the verifier reads, so such a provider is called without streaming.
    options.streaming_enabled = Some(model.streaming);
    options.env = Some(std::rc::Rc::new(sb_log::runtime_paths::Env::from(
        sb_replay::tool_failure_env(),
    )));
    options
}

pub fn incoming(
    channel_type: ChannelType,
    chat: &str,
    conversation: Option<&str>,
    user: &str,
    text: &str,
) -> IncomingMessage {
    IncomingMessage {
        channel_type,
        chat_id: chat.to_owned(),
        conversation_id: conversation.map(str::to_owned),
        monitor_scope: None,
        user_id: user.to_owned(),
        text: js(text),
        attachments: None,
        reply_to: None,
        reply_token: None,
        timestamp: sb_rt::date_now(),
    }
}

/// `orch.handleMessage` on the cli channel.
pub async fn say(orch: &Rc<Orchestrator>, chat: &str, user: &str, text: &str) {
    orch.handle_message(incoming(ChannelType::Cli, chat, None, user, text))
        .await
        .unwrap();
}

struct Io {
    signal: AbortSignal,
    events: Rc<RefCell<Vec<ProgressInput>>>,
}

impl IOStrategy for Io {
    fn mode(&self) -> RunnerMode {
        RunnerMode::Worker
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

/// A run's request: `{ prompt, chatId, channelType: "cli" }`.
pub fn request(prompt: &str, chat: &str) -> AgentRunRequest {
    AgentRunRequest {
        prompt: js(prompt),
        chat_id: chat.to_owned(),
        channel_type: "cli".to_owned(),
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

/// A background run through the runner seam, with the events it sent.
pub async fn work(
    orch: &Rc<Orchestrator>,
    request: AgentRunRequest,
    abort: &AbortController,
) -> (AgentRunResult, Vec<ProgressInput>) {
    let runner = select_agent_runner(&EngineShell(orch.clone()), RunnerMode::Worker).unwrap();
    let events = Rc::new(RefCell::new(Vec::new()));
    let io = Rc::new(Io {
        signal: abort.signal().clone(),
        events: events.clone(),
    });
    let result = runner.run(request, io).await.unwrap();
    let events = events.borrow().clone();
    (result, events)
}

fn block(content: &MessageContent) -> Value {
    let mut object = Object::new();
    match content {
        MessageContent::Text { text } => {
            object.insert("type", Value::from("text"));
            object.insert("text", Value::String(text.clone()));
        }
        MessageContent::ToolUse { id, name, input } => {
            object.insert("type", Value::from("tool_use"));
            object.insert("id", id.clone());
            object.insert("name", Value::from(name.as_str()));
            object.insert("input", input.clone());
        }
        MessageContent::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => {
            object.insert("type", Value::from("tool_result"));
            object.insert("tool_use_id", tool_use_id.clone());
            object.insert("content", Value::String(content.clone()));
            if let Some(is_error) = is_error {
                object.insert("is_error", Value::Bool(*is_error));
            }
        }
        MessageContent::Image { .. } => {
            object.insert("type", Value::from("image"));
        }
    }
    Value::Object(object)
}

/// A message as `JSON.stringify` writes it.
pub fn json_of(message: &ConversationMessage) -> String {
    let mut object = Object::new();
    match message {
        ConversationMessage::User(user) => {
            object.insert("role", Value::from("user"));
            object.insert(
                "content",
                match &user.content {
                    UserContent::Text(text) => Value::String(text.clone()),
                    UserContent::Blocks(blocks) => Value::Array(blocks.iter().map(block).collect()),
                },
            );
        }
        ConversationMessage::Assistant(assistant) => {
            object.insert("role", Value::from("assistant"));
            object.insert("content", Value::String(assistant.content.clone()));
            if let Some(calls) = &assistant.tool_calls {
                let calls = calls.iter().map(|call| {
                    let mut object = Object::new();
                    object.insert("id", call.id.clone());
                    object.insert("name", Value::from(call.name.as_str()));
                    object.insert("input", call.input.clone());
                    Value::Object(object)
                });
                object.insert("tool_calls", Value::Array(calls.collect()));
            }
        }
    }
    sb_js::json::stringify(&Value::Object(object)).unwrap()
}

pub fn json_all(messages: &[ConversationMessage]) -> String {
    messages.iter().map(json_of).collect::<Vec<_>>().join(",")
}
