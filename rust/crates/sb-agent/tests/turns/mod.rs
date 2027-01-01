//! The orchestrator of a whole turn, as `fixtures/sb-agent/W8-AG2/turn.ts` builds it.

use crate::common::*;
use crate::memory::Memory;
use sb_agent::agents::orchestrator::EngineShell;
use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorChannel, OrchestratorOptions};
use sb_config::config::strada_deps::StradaDepsStatus;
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
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_core_interface::{ToolCategory, ToolMetadata, ToolRiskLevel};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelInteractive, IChannelSender, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_contracts::learning::types::DEFAULT_LEARNING_CONFIG;
use sb_engine::agent_core::runner::agent_runner::IOStrategy;
use sb_engine::agent_core::runner::runner_factory::select_agent_runner;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::runner::agent_runner::{AgentRunRequest, RunnerMode};
use sb_learning::learning::pipeline::learning_pipeline::facade::LearningPipeline;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_records::metrics::metrics_recorder::MetricsRecorder;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_replay::TempDir;
use sb_rt::{AbortController, AbortReason, AbortSignal, Thrown};
use sb_rt::{BusListener, Emit, Event, Handled};
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimiter};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

type Trace = Rc<RefCell<Vec<Value>>>;

fn array(items: Vec<Value>) -> Value {
    Value::Array(items)
}

fn js(text: &JsString) -> Value {
    Value::String(text.clone())
}

/// A cancel arrives as the k-th call into a collaborator starts.
#[derive(Clone)]
struct Points {
    lines: Rc<RefCell<Vec<Value>>>,
    abort: Rc<AbortController>,
    calls: Rc<Cell<f64>>,
    cancel_at: Option<f64>,
    /// The first message sent stays under way until this call.
    hold_send_until: Option<f64>,
    held: sb_rt::Task<()>,
    since: Rc<RefCell<Option<Ticks>>>,
    trace: Trace,
}

type Ticks = Box<dyn Fn() -> Value>;

impl Points {
    fn drain(&self) {
        let fresh = logs();
        let fresh = fresh.as_array().unwrap().iter().cloned();
        self.lines.borrow_mut().extend(fresh);
    }

    fn point(&self) {
        self.drain();
        self.calls.set(self.calls.get() + 1.0);
        if Some(self.calls.get()) == self.cancel_at {
            self.trace.borrow_mut().push(array(vec![s("cancel")]));
            self.abort.abort(AbortReason::Aborted);
        }
        if Some(self.calls.get()) == self.hold_send_until {
            *self.since.borrow_mut() = Some(Box::new(ticker()));
            self.held.settle(());
        }
    }
}

struct Model {
    points: Points,
    streaming: bool,
    project: String,
    /// The messages are kept as a hash.
    compact: bool,
    replies: RefCell<VecDeque<Value>>,
    trace: Trace,
}

fn block(content: &MessageContent) -> Value {
    match content {
        MessageContent::Text { text } => obj(vec![("type", s("text")), ("text", js(text))]),
        MessageContent::ToolUse { id, name, input } => obj(vec![
            ("type", s("tool_use")),
            ("id", id.clone()),
            ("name", s(name)),
            ("input", input.clone()),
        ]),
        MessageContent::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => {
            let mut entries = vec![
                ("type", s("tool_result")),
                ("tool_use_id", tool_use_id.clone()),
                ("content", js(content)),
            ];
            if let Some(is_error) = is_error {
                entries.push(("is_error", Value::Bool(*is_error)));
            }
            obj(entries)
        }
        MessageContent::Image { .. } => s("image"),
    }
}

fn message(message: &ConversationMessage) -> Value {
    match message {
        ConversationMessage::User(user) => obj(vec![
            ("role", s("user")),
            (
                "content",
                match &user.content {
                    UserContent::Text(text) => js(text),
                    UserContent::Blocks(blocks) => array(blocks.iter().map(block).collect()),
                },
            ),
        ]),
        ConversationMessage::Assistant(assistant) => {
            let mut entries = vec![
                ("role", s("assistant")),
                ("content", js(&assistant.content)),
            ];
            if let Some(calls) = &assistant.tool_calls {
                let calls = calls.iter().map(|call| {
                    obj(vec![
                        ("id", call.id.clone()),
                        ("name", s(&call.name)),
                        ("input", call.input.clone()),
                    ])
                });
                entries.push(("tool_calls", array(calls.collect())));
            }
            obj(entries)
        }
    }
}

/// FNV-1a over the UTF-16 units of the masked text.
fn fnv(text: &str, project: &str) -> f64 {
    let text = named(text, project);
    let hash = text.encode_utf16().fold(0x811c_9dc5_u32, |h, unit| {
        (h ^ u32::from(unit)).wrapping_mul(0x0100_0193)
    });
    f64::from(hash)
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Model {
    fn name(&self) -> String {
        "mock".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: self.streaming,
            ..capabilities(false)
        }
    }
    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        self.streaming.then_some(self as Rc<dyn IStreamingProvider>)
    }
    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let reply = self.ask("chat", system_prompt, messages, tools);
        respond(&reply)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Model {
    async fn chat_stream(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let reply = self.ask("stream", system_prompt, messages, tools);
        if truthy(&reply, "hang") {
            return std::future::pending().await;
        }
        let response = respond(&reply)?;
        if !response.text.units().is_empty() {
            on_chunk(response.text.clone());
        }
        Ok(response)
    }
}

impl Model {
    /// Records what a call was sent and takes the next reply.
    fn ask(
        &self,
        kind: &str,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
    ) -> Value {
        self.points.point();
        let messages_len = messages.len() as f64;
        let sent = array(messages.iter().map(message).collect());
        let names = strings(tools.into_iter().map(|tool| tool.name));
        let prompt = Value::from(fnv(&system_prompt.to_string_lossy(), &self.project));
        let line = if self.compact {
            let json = named(&sb_js::json::stringify(&sent).unwrap(), &self.project);
            vec![
                s(kind),
                Value::from(messages_len),
                Value::from(fnv(&json, &self.project)),
                names,
                prompt,
                Value::from(json.encode_utf16().count() as f64),
            ]
        } else {
            vec![s(kind), sent, names, prompt]
        };
        self.trace.borrow_mut().push(array(line));
        let reply = self.replies.borrow_mut().pop_front();
        reply.unwrap_or_else(|| obj(vec![("text", s("**DONE** nothing left."))]))
    }
}

fn respond(reply: &Value) -> Result<ProviderResponse, AppError> {
    if let Some(message) = text(reply, "throws") {
        return Err(AppError::new(message.as_str()));
    }
    let tool_calls: Vec<ToolCall> = list(reply, "calls")
        .iter()
        .map(|call| ToolCall {
            id: call.get("id").cloned().unwrap(),
            name: text(call, "name").unwrap(),
            input: call.get("input").cloned().unwrap(),
            provider_metadata: None,
        })
        .collect();
    let mut response = response(JsString::from(
        text(reply, "text").unwrap_or_default().as_str(),
    ));
    if !tool_calls.is_empty() {
        response.stop_reason = StopReason::ToolUse;
    }
    response.tool_calls = tool_calls;
    response.usage = Some(TokenUsage {
        input_tokens: 12.0,
        output_tokens: 5.0,
        total_tokens: 17.0,
        ..Default::default()
    });
    Ok(response)
}

/// A tool's run, settled once it has happened.
type Ran = Rc<RefCell<HashMap<String, (sb_rt::Task<()>, bool)>>>;

fn ran_signal(ran: &Ran, name: &str) -> sb_rt::Task<()> {
    ran.borrow_mut()
        .entry(name.to_owned())
        .or_insert_with(|| (sb_rt::Task::pending(), false))
        .0
        .clone()
}

struct Recorded {
    points: Points,
    read_only: bool,
    /// Held until this tool has run.
    after: Option<String>,
    throws: Option<String>,
    ran: Ran,
    name: String,
    content: String,
    is_error: bool,
    trace: Trace,
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Recorded {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn description(&self) -> String {
        format!("the {} tool", self.name)
    }
    fn input_schema(&self) -> Object {
        let mut schema = Object::new();
        schema.insert("type", s("object"));
        schema.insert("properties", Value::Object(Object::new()));
        schema
    }
    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.points.point();
        self.trace
            .borrow_mut()
            .push(array(vec![s("tool"), s(&self.name), Value::Object(input)]));
        if let Some(after) = &self.after {
            ran_signal(&self.ran, after).await;
        }
        self.trace
            .borrow_mut()
            .push(array(vec![s("ran"), s(&self.name)]));
        ran_signal(&self.ran, &self.name).settle(());
        if let Some(message) = &self.throws {
            return Err(AppError::new(message.as_str()));
        }
        Ok(ToolExecutionResult {
            content: JsString::from(self.content.as_str()),
            is_error: Some(self.is_error),
            metadata: None,
        })
    }
}

impl ITool for Recorded {
    fn metadata(&self) -> Option<ToolMetadata> {
        self.read_only.then(|| ToolMetadata {
            name: self.name.clone(),
            description: format!("the {} tool", self.name),
            category: ToolCategory::File,
            risk_level: ToolRiskLevel::Safe,
            is_read_only: true,
            requires_confirmation: false,
            examples: None,
            version: None,
            author: None,
            dependencies: None,
            tags: None,
        })
    }
}

struct Chat {
    points: Points,
    sends: Cell<usize>,
    trace: Trace,
    /// One answer to every question, or the answers in turn and then "No".
    confirm: Option<Value>,
    asked: Cell<usize>,
    cannot_confirm: bool,
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Chat {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.trace
            .borrow_mut()
            .push(array(vec![s("text"), s(chat_id), js(text)]));
        Ok(())
    }
    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.trace
            .borrow_mut()
            .push(array(vec![s("markdown"), s(chat_id), js(markdown)]));
        if self.points.hold_send_until.is_none() {
            return Ok(());
        }
        match self.sends.replace(self.sends.get() + 1) {
            0 => self.points.held.clone().await,
            1 => {
                let ticks = self.points.since.borrow().as_ref().map(|ticks| ticks());
                self.trace
                    .borrow_mut()
                    .push(array(vec![s("ticks"), ticks.unwrap_or(Value::Null)]));
            }
            _ => {}
        }
        Ok(())
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Chat {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        self.trace.borrow_mut().push(array(vec![
            s("confirm"),
            js(&req.question),
            array(req.options.iter().map(js).collect()),
            req.details.as_ref().map_or(Value::Null, js),
        ]));
        let answer = match self.confirm.as_ref().unwrap() {
            Value::Array(answers) => answers.get(self.asked.replace(self.asked.get() + 1)),
            answer => Some(answer),
        };
        Ok(answer.map_or_else(|| JsString::from("No"), |a| a.as_str().unwrap().clone()))
    }
}

impl Channel for Chat {
    fn can_request_confirmation(&self, _: &str) -> Option<bool> {
        self.cannot_confirm.then_some(false)
    }
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        self.confirm.is_some().then_some(self)
    }
}

/// Counts microtasks from now on; it stops after 500, so that the loop goes on.
pub fn ticker() -> impl Fn() -> Value + 'static {
    let ticks = Rc::new(Cell::new(0.0));
    let count = ticks.clone();
    drop(sb_rt::start(async move {
        while count.get() < 500.0 {
            sb_rt::yield_now().await;
            count.set(count.get() + 1.0);
        }
    }));
    move || Value::from(ticks.get())
}

fn text_of(v: &Value, key: &str) -> String {
    text(v, key).unwrap()
}

pub async fn turns(input: Value) -> Value {
    let project = TempDir::new().unwrap();
    for file in list(&input, "files") {
        let name = file.as_str().unwrap().to_string_lossy();
        let text = format!("class {name} {{}}\n");
        std::fs::write(format!("{}/{name}", project.path()), text).unwrap();
    }
    let trace: Trace = Trace::default();
    mark();
    let points = Points {
        lines: Rc::default(),
        abort: Rc::new(AbortController::new()),
        calls: Rc::default(),
        cancel_at: input.get("cancelAt").and_then(Value::as_number),
        hold_send_until: input.get("holdSendUntil").and_then(Value::as_number),
        held: sb_rt::Task::pending(),
        since: Rc::default(),
        trace: trace.clone(),
    };
    let model = Rc::new(Model {
        points: points.clone(),
        streaming: truthy(&input, "streaming"),
        project: project.path().to_owned(),
        compact: truthy(&input, "worker") || truthy(&input, "compact"),
        replies: RefCell::new(list(&input, "replies").iter().cloned().collect()),
        trace: trace.clone(),
    });
    let ran = Ran::default();
    let tools: Vec<Rc<dyn ITool>> = list(&input, "tools")
        .iter()
        .map(|tool| {
            Rc::new(Recorded {
                points: points.clone(),
                read_only: truthy(tool, "readOnly"),
                after: text(tool, "after"),
                throws: text(tool, "throws"),
                ran: ran.clone(),
                name: text(tool, "name").unwrap(),
                content: text(tool, "content")
                    .unwrap_or_else(|| format!("{} done", text(tool, "name").unwrap())),
                is_error: truthy(tool, "isError"),
                trace: trace.clone(),
            }) as Rc<dyn ITool>
        })
        .collect();
    let channel: Rc<dyn OrchestratorChannel> = Rc::new(Chat {
        points: points.clone(),
        sends: Cell::default(),
        trace: trace.clone(),
        confirm: input.get("confirm").cloned(),
        asked: Cell::default(),
        cannot_confirm: truthy(&input, "cannotConfirm"),
    });
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    let mut options = OrchestratorOptions::new(
        Rc::new(Providers(model)),
        tools,
        channel,
        project.path().to_owned(),
        health,
    );
    let memory = Rc::new(Memory::default());
    options.memory_manager = Some(memory.clone());
    options.memory_db_path = Some(format!("{}/memory", project.path()));
    options.event_emitter = Some(Rc::new(Emitted(points.clone())));
    options.read_only = false;
    options.require_confirmation = truthy(&input, "requireConfirmation");
    options.streaming_enabled = Some(truthy(&input, "streaming"));
    if truthy(&input, "streaming") {
        options.stream_initial_timeout_ms = Some(400.0);
        options.stream_stall_timeout_ms = Some(400.0);
    }
    if truthy(&input, "depsMissing") {
        options.strada_deps = Some(StradaDepsStatus::default());
    }
    if let Some(limit) = input.get("messagesPerMinute").and_then(Value::as_number) {
        let limits = RateLimitOptions {
            messages_per_minute: Some(limit),
            ..RateLimitOptions::default()
        };
        options.rate_limiter = Some(Rc::new(RateLimiter::new(limits, None).unwrap()));
    }
    // The stores a turn leaves rows in.
    let db = sb_sqlite::Db::spawn().unwrap();
    let records = truthy(&input, "records");
    let mut stores = None;
    if records {
        let metrics = Rc::new(MetricsStorage::new(
            db.clone(),
            format!("{}/metrics.db", project.path()),
        ));
        metrics.initialize().unwrap();
        let learning = LearningStorage::new(db.clone(), format!("{}/learning.db", project.path()));
        learning.initialize().unwrap();
        let mut config = DEFAULT_LEARNING_CONFIG.clone();
        config.enabled = true;
        config.batch_size = 1.0;
        options.metrics_recorder = Some(Rc::new(MetricsRecorder::new(metrics.clone())));
        options.learning_pipeline = Some(Rc::new(
            LearningPipeline::new(learning.clone(), config, None, None, None).unwrap(),
        ));

        stores = Some((metrics, learning));
    }
    let orchestrator = Orchestrator::new(options).unwrap();
    let bus = WorkspaceBus::new(|_| {}, sb_rt::date_now);
    workspace(&bus, &trace);
    orchestrator.set_workspace_bus(bus);
    let messages = list(&input, "messages");
    let chats = if truthy(&input, "worker") {
        work(&orchestrator, &input, &points).await;
        orchestrator.drain_workspace_code_events().await;
        &[]
    } else {
        messages
    };
    // The question about the modules is open, as a finished install of the core leaves it.
    if truthy(&input, "modulesAsked") {
        orchestrator.ask_about_modules_for_tests(&text_of(&input, "chat"), "user-1");
    }
    // A message is its text, or its text with the chat and the person it comes from.
    let with_ticks = truthy(&input, "ticks");
    let send = |i: usize, message: &Value| {
        let chat = text(message, "chat").unwrap_or_else(|| text_of(&input, "chat"));
        let user = text(message, "user").unwrap_or_else(|| "user-1".to_owned());
        let said = message.get("text").unwrap_or(message);
        let ticks = ticker();
        let handled = orchestrator.handle_message(IncomingMessage {
            channel_type: ChannelType::Cli,
            chat_id: chat,
            conversation_id: None,
            monitor_scope: None,
            user_id: user,
            text: said.as_str().unwrap().clone(),
            attachments: None,
            reply_to: None,
            reply_token: None,
            timestamp: sb_rt::date_now(),
        });
        let (trace, points) = (trace.clone(), points.clone());
        let host = orchestrator.clone();
        sb_rt::start(async move {
            let line = match sb_rt::start(handled).await {
                Ok(()) if with_ticks => array(vec![s("handled"), Value::from(i as f64), ticks()]),
                Ok(()) => array(vec![s("handled"), Value::from(i as f64)]),
                Err(e) => array(vec![s("threw"), Value::from(i as f64), s(&e.message)]),
            };
            trace.borrow_mut().push(line);
            // Files the turn touched are read and announced behind it.
            host.drain_workspace_code_events().await;
            points.drain();
        })
    };
    // Sent together, they are answered one after the other.
    if truthy(&input, "concurrent") {
        let all: Vec<_> = chats.iter().enumerate().map(|(i, m)| send(i, m)).collect();
        for one in all {
            one.await;
        }
    } else {
        for (i, message) in chats.iter().enumerate() {
            send(i, message).await;
        }
    }
    orchestrator.dispose().await;

    let stored = memory
        .stored
        .borrow()
        .iter()
        .map(|(chat, summary)| array(vec![s(chat), js(summary)]))
        .collect();
    let sessions = format!("{}/memory/sessions", project.path());
    let mut names: Vec<String> = std::fs::read_dir(&sessions)
        .map(|entries| {
            entries
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    // Turns sent together write one session file twice over, and either write may land last.
    if truthy(&input, "concurrent") {
        names.clear();
    }
    let files = names
        .iter()
        .map(|name| {
            let file = std::fs::read_to_string(format!("{sessions}/{name}")).unwrap();
            array(vec![s(name), sb_js::json::parse(&file).unwrap()])
        })
        .collect();
    let trace = array(trace.borrow().clone());
    points.drain();
    let mut result = vec![
        ("trace", trace),
        ("logs", array(points.lines.borrow().clone())),
        ("stored", array(stored)),
        ("files", array(files)),
    ];
    if let Some((metrics, learning)) = stores {
        learning.close().unwrap();
        metrics.close().unwrap();
        let rows = [
            ("learning.db", "trajectories"),
            ("metrics.db", "task_metrics"),
        ]
        .map(|(file, table)| {
            let handle = db.open(&format!("{}/{file}", project.path())).unwrap();
            let sql = format!("SELECT * FROM {table} ORDER BY rowid");
            let rows = db
                .with(&handle, move |c| sb_sqlite::all(c, &sql, &[]))
                .unwrap();
            array(rows.into_iter().map(Value::Object).collect())
        });
        result.push(("rows", array(rows.to_vec())));
    }
    mask(obj(result), &project.path())
}

/// The tool results the run announces.
struct Emitted(Points);

impl Emit<LearningEvent> for Emitted {
    fn emit(&self, event: &LearningEvent) {
        self.0.drain();
        let LearningEvent::ToolResult(p) = event else {
            return;
        };
        self.0.trace.borrow_mut().push(array(vec![
            s("emit"),
            s("tool:result"),
            s(&p.tool_name),
            Value::Bool(p.success),
            js(&p.output),
            p.task_run_id.as_deref().map_or(Value::Null, s),
            p.applied_instinct_ids.clone().map_or(Value::Null, strings),
        ]));
    }
}

/// What the workspace is told, as the dashboard would serialize it.
fn workspace(bus: &WorkspaceBus, trace: &Trace) {
    for name in [
        "monitor:agent_activity",
        "canvas:shapes_add",
        "workspace:mode_suggest",
        "code:terminal_output",
        "code:file_open",
        "code:file_update",
    ] {
        let trace = trace.clone();
        let listener: BusListener<WorkspaceEvent> = Rc::new(move |event: &WorkspaceEvent| {
            trace
                .borrow_mut()
                .push(array(vec![s("ws"), s(event.name()), payload(event)]));
            Handled::Done(Ok(()))
        });
        bus.on(name, &listener);
    }
}

fn some(entries: Vec<(&str, Option<Value>)>) -> Value {
    let present = entries
        .into_iter()
        .filter_map(|(key, value)| Some((key, value?)));
    obj(present.collect())
}

fn payload(event: &WorkspaceEvent) -> Value {
    match event {
        WorkspaceEvent::MonitorAgentActivity(p) => some(vec![
            ("taskId", p.task_id.as_deref().map(s)),
            ("action", Some(s(&p.action))),
            ("tool", p.tool.as_deref().map(s)),
            ("detail", Some(js(&p.detail))),
            ("timestamp", Some(Value::from(p.timestamp))),
            ("conversationId", p.conversation_id.as_deref().map(s)),
        ]),
        WorkspaceEvent::CanvasShapesAdd(p) => some(vec![
            (
                "shapes",
                Some(array(
                    p.shapes
                        .iter()
                        .map(|shape| {
                            obj(vec![
                                ("type", s(&shape.r#type)),
                                ("id", s(&shape.id)),
                                ("props", Value::Object(shape.props.clone())),
                            ])
                        })
                        .collect(),
                )),
            ),
            ("conversationId", p.conversation_id.as_deref().map(s)),
        ]),
        WorkspaceEvent::WorkspaceModeSuggest(p) => some(vec![
            ("mode", Some(s(&p.mode))),
            ("reason", Some(js(&p.reason))),
            ("conversationId", p.conversation_id.as_deref().map(s)),
        ]),
        WorkspaceEvent::CodeTerminalOutput(p) => some(vec![
            ("content", Some(js(&p.content))),
            ("command", p.command.as_ref().map(js)),
            ("conversationId", p.conversation_id.as_deref().map(s)),
        ]),
        WorkspaceEvent::CodeFileOpen(p) => some(vec![
            ("path", Some(s(&p.path))),
            ("content", Some(js(&p.content))),
            ("language", Some(s(&p.language))),
            ("touchedStatus", p.touched_status.map(|t| s(t.as_str()))),
            ("conversationId", p.conversation_id.as_deref().map(s)),
        ]),
        WorkspaceEvent::CodeFileUpdate(p) => some(vec![
            ("path", Some(s(&p.path))),
            ("diff", Some(js(&p.diff))),
            ("original", Some(js(&p.original))),
            ("modified", Some(js(&p.modified))),
            ("language", p.language.as_deref().map(s)),
            ("conversationId", p.conversation_id.as_deref().map(s)),
        ]),
        other => panic!("unrecorded event {}", other.name()),
    }
}

struct Io {
    points: Points,
    signal: AbortSignal,
}

impl IOStrategy for Io {
    fn mode(&self) -> RunnerMode {
        RunnerMode::Worker
    }
    fn on_event(&self, event: ProgressInput) -> Result<(), Thrown> {
        let kind = match &event {
            ProgressInput::Update(_) => "progress",
            ProgressInput::Event(e) => e.body.event_type(),
        };
        // W7-15: the acknowledgement race is left out of the port.
        if matches!(kind, "heartbeat" | "intent.ack") {
            return Ok(());
        }
        self.points.point();
        self.points
            .trace
            .borrow_mut()
            .push(array(vec![s("event"), s(kind)]));
        Ok(())
    }
    fn deliver_final(&self, _: &JsString, _: &AgentState) -> Result<(), Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        self.signal.clone()
    }
}

/// A background run through the runner, as a task's executor starts one.
async fn work(orchestrator: &Rc<Orchestrator>, input: &Value, points: &Points) {
    let (trace, signal) = (&points.trace, points.abort.signal().clone());
    let runner =
        select_agent_runner(&EngineShell(orchestrator.clone()), RunnerMode::Worker).unwrap();
    let request = AgentRunRequest {
        prompt: list(input, "messages")[0].as_str().unwrap().clone(),
        chat_id: text_of(input, "chat"),
        channel_type: "cli".to_owned(),
        conversation_id: None,
        user_id: Some("user-1".to_owned()),
        instinct_owner: None,
        task_run_id: Some("run-1".to_owned()),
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
    let io = Rc::new(Io {
        points: points.clone(),
        signal,
    });
    let line = match runner.run(request, io).await {
        Ok(r) => array(vec![
            s("result"),
            s(r.status.as_str()),
            js(&r.final_text),
            r.reason.as_deref().map_or(Value::Null, s),
            strings(r.touched_files),
            strings(r.tool_trace.into_iter().map(|t| t.tool_name)),
        ]),
        Err(e) => array(vec![s("threw"), s(&e.message)]),
    };
    trace.borrow_mut().push(line);
}

/// The run's folder as it stands in a text, in JSON and in JSON inside JSON.
pub fn named(text: &str, project: &str) -> String {
    let escaped = |s: &str| {
        let out = sb_js::json::stringify(&Value::String(s.into())).unwrap_or_default();
        let out = out.to_string();
        out.trim_start_matches('"').trim_end_matches('"').to_owned()
    };
    let once = escaped(project);
    [escaped(&once), once, project.to_owned()]
        .iter()
        .fold(text.to_owned(), |text, spelling| {
            text.replace(spelling, "<project>")
        })
}

/// Ids, instants and the run's folder differ from run to run (as the script masks them).
pub fn mask(value: Value, project: &str) -> Value {
    let text = named(&sb_js::json::stringify(&value).unwrap(), project);
    let patterns = [
        (
            "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
            "<uuid>",
        ),
        (r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z", "<date>"),
        (r"(?<![\d.])1[6-9]\d{11}(?![\d.])", "0"),
        // A count of characters follows the length of the run's folder.
        (r#"(?<=Chars\\":)\d+"#, "0"),
        (r#"(?<=contextLayerHeads\\":\[)[^\]]*"#, ""),
        // Where a failed tool's output is kept: the machine's own folder and clock.
        (
            r#"(?<=archived\\":\\")(?:(?:<project>|[A-Za-z]:)\\+[^"]*?(?=\\*")|[^\\]*)"#,
            "<file>",
        ),
    ];
    let mut text = JsString::from(text.as_str());
    for (pattern, with) in patterns {
        text = replace_all(&text, pattern, with);
    }
    sb_js::json::parse(&text.to_string_lossy()).unwrap()
}

pub fn replace_all(text: &JsString, pattern: &str, with: &str) -> JsString {
    let units: Vec<u16> = pattern.encode_utf16().collect();
    let mut regex = sb_js::jsre::RegExp::new(&units, "g").unwrap();
    let source = text.units();
    let (mut out, mut kept) = (Vec::new(), 0);
    while let Some(found) = regex.exec(source) {
        let (start, end) = found.captures[0].unwrap();
        out.extend_from_slice(&source[kept..start]);
        out.extend(with.encode_utf16());
        kept = end;
    }
    out.extend_from_slice(&source[kept..]);
    JsString::from_units(out)
}

/// The provider's copy of a message has no harness marks; the port's messages never carry them.
pub fn without_marks(mut expected: Value) -> Value {
    let Some(trace) = expected.get("trace").and_then(Value::as_array) else {
        return expected;
    };
    let trace = trace
        .iter()
        .map(|entry| {
            // A hashed entry has four parts and was stripped as it was recorded.
            let Some([kind, messages, tools, prompt]) = entry.as_array() else {
                return entry.clone();
            };
            if !matches!(
                kind.as_str().map(JsString::to_string_lossy).as_deref(),
                Some("chat" | "stream")
            ) {
                return entry.clone();
            }
            let messages = messages.as_array().unwrap().iter().map(|message| {
                let mut message = message.as_object().unwrap().clone();
                message.remove("taskTurn");
                message.remove("systemTurn");
                Value::Object(message)
            });
            array(vec![
                kind.clone(),
                array(messages.collect()),
                tools.clone(),
                prompt.clone(),
            ])
        })
        .collect();
    if let Value::Object(object) = &mut expected {
        object.insert("trace", array(trace));
    }
    expected
}
