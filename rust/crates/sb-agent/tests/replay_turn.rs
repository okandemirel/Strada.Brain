//! `fixtures/sb-agent/W8-AG2/turn.ts`: whole turns through `handle_message`.

#![allow(clippy::unwrap_used, clippy::unimplemented)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::Path;
use std::rc::Rc;

use common::*;
use sb_agent::agents::orchestrator::EngineShell;
use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorChannel, OrchestratorOptions};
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
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelInteractive, IChannelSender, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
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
use sb_replay::{Outcome, TempDir};
use sb_rt::{AbortController, AbortReason, AbortSignal, Thrown};

mod memory;
use memory::Memory;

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
    abort: Rc<AbortController>,
    calls: Rc<Cell<f64>>,
    cancel_at: Option<f64>,
    trace: Trace,
}

impl Points {
    fn point(&self) {
        self.calls.set(self.calls.get() + 1.0);
        if Some(self.calls.get()) == self.cancel_at {
            self.trace.borrow_mut().push(array(vec![s("cancel")]));
            self.abort.abort(AbortReason::Aborted);
        }
    }
}

struct Model {
    points: Points,
    streaming: bool,
    /// The project of a background run, whose messages are kept as a hash.
    compact: Option<String>,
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

/// FNV-1a over the UTF-16 units of the masked JSON.
fn fnv(value: &Value, project: &str) -> f64 {
    let text = sb_js::json::stringify(value)
        .unwrap()
        .replace(project, "<project>");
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
        _system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let reply = self.ask("chat", messages, tools);
        respond(&reply)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Model {
    async fn chat_stream(
        &self,
        _system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let reply = self.ask("stream", messages, tools);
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
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
    ) -> Value {
        self.points.point();
        let sent = array(messages.iter().map(message).collect());
        let names = strings(tools.into_iter().map(|tool| tool.name));
        let line = match &self.compact {
            Some(project) => vec![
                s(kind),
                Value::from(messages.len() as f64),
                Value::from(fnv(&sent, project)),
                names,
            ],
            None => vec![s(kind), sent, names],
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

struct Recorded {
    points: Points,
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
        Ok(ToolExecutionResult {
            content: JsString::from(self.content.as_str()),
            is_error: Some(self.is_error),
            metadata: None,
        })
    }
}

impl ITool for Recorded {}

struct Chat {
    trace: Trace,
    confirm: Option<String>,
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
        Ok(JsString::from(self.confirm.clone().unwrap().as_str()))
    }
}

impl Channel for Chat {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        self.confirm.is_some().then_some(self)
    }
}

fn text_of(v: &Value, key: &str) -> String {
    text(v, key).unwrap()
}

async fn turns(input: Value) -> Value {
    let project = TempDir::new().unwrap();
    for file in list(&input, "files") {
        let name = file.as_str().unwrap().to_string_lossy();
        let text = format!("class {name} {{}}\n");
        std::fs::write(format!("{}/{name}", project.path()), text).unwrap();
    }
    let trace: Trace = Trace::default();
    let points = Points {
        abort: Rc::new(AbortController::new()),
        calls: Rc::default(),
        cancel_at: input.get("cancelAt").and_then(Value::as_number),
        trace: trace.clone(),
    };
    let model = Rc::new(Model {
        points: points.clone(),
        streaming: truthy(&input, "streaming"),
        compact: (truthy(&input, "worker") || truthy(&input, "compact"))
            .then(|| project.path().to_owned()),
        replies: RefCell::new(list(&input, "replies").iter().cloned().collect()),
        trace: trace.clone(),
    });
    let tools: Vec<Rc<dyn ITool>> = list(&input, "tools")
        .iter()
        .map(|tool| {
            Rc::new(Recorded {
                points: points.clone(),
                name: text(tool, "name").unwrap(),
                content: text(tool, "content")
                    .unwrap_or_else(|| format!("{} done", text(tool, "name").unwrap())),
                is_error: truthy(tool, "isError"),
                trace: trace.clone(),
            }) as Rc<dyn ITool>
        })
        .collect();
    let channel: Rc<dyn OrchestratorChannel> = Rc::new(Chat {
        trace: trace.clone(),
        confirm: text(&input, "confirm"),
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
    options.read_only = false;
    options.require_confirmation = truthy(&input, "requireConfirmation");
    options.streaming_enabled = Some(truthy(&input, "streaming"));
    if truthy(&input, "streaming") {
        options.stream_initial_timeout_ms = Some(400.0);
        options.stream_stall_timeout_ms = Some(400.0);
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
    let messages = list(&input, "messages");
    let chats = if truthy(&input, "worker") {
        work(&orchestrator, &input, &trace, points.abort.signal().clone()).await;
        &[]
    } else {
        messages
    };
    for (i, text) in chats.iter().enumerate() {
        let handled = orchestrator
            .handle_message(IncomingMessage {
                channel_type: ChannelType::Cli,
                chat_id: text_of(&input, "chat"),
                conversation_id: None,
                monitor_scope: None,
                user_id: "user-1".to_owned(),
                text: text.as_str().unwrap().clone(),
                attachments: None,
                reply_to: None,
                reply_token: None,
                timestamp: sb_rt::date_now(),
            })
            .await;
        trace.borrow_mut().push(match handled {
            Ok(()) => array(vec![s("handled"), Value::from(i as f64)]),
            Err(e) => array(vec![s("threw"), Value::from(i as f64), s(&e.message)]),
        });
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
    let files = names
        .iter()
        .map(|name| {
            let file = std::fs::read_to_string(format!("{sessions}/{name}")).unwrap();
            array(vec![s(name), sb_js::json::parse(&file).unwrap()])
        })
        .collect();
    let trace = array(trace.borrow().clone());
    let mut result = vec![
        ("trace", trace),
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

struct Io {
    signal: AbortSignal,
}

impl IOStrategy for Io {
    fn mode(&self) -> RunnerMode {
        RunnerMode::Worker
    }
    fn on_event(&self, _: ProgressInput) -> Result<(), Thrown> {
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
async fn work(orchestrator: &Rc<Orchestrator>, input: &Value, trace: &Trace, signal: AbortSignal) {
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
    let io = Rc::new(Io { signal });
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

/// Ids, instants and the run's folder differ from run to run (as the script masks them).
fn mask(value: Value, project: &str) -> Value {
    let text = sb_js::json::stringify(&value)
        .unwrap()
        .replace(project, "<project>");
    let patterns = [
        (
            "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
            "<uuid>",
        ),
        (r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z", "<date>"),
        (r"(?<![\d.])1[6-9]\d{11}(?![\d.])", "0"),
    ];
    let mut text = JsString::from(text.as_str());
    for (pattern, with) in patterns {
        text = replace_all(&text, pattern, with);
    }
    sb_js::json::parse(&text.to_string_lossy()).unwrap()
}

fn replace_all(text: &JsString, pattern: &str, with: &str) -> JsString {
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
fn without_marks(mut expected: Value) -> Value {
    let Some(trace) = expected.get("trace").and_then(Value::as_array) else {
        return expected;
    };
    let trace = trace
        .iter()
        .map(|entry| {
            // A hashed entry has four parts and was stripped as it was recorded.
            let Some([kind, messages, tools]) = entry.as_array() else {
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
            array(vec![kind.clone(), array(messages.collect()), tools.clone()])
        })
        .collect();
    if let Value::Object(object) = &mut expected {
        object.insert("trace", array(trace));
    }
    expected
}

#[test]
fn the_recorded_turns_replay_equal() {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("error", &format!("{}/turn.log", logs.path())).unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W8-AG2/turn.json");
    let mut cases = sb_replay::load(&fixture).unwrap();
    for case in &mut cases {
        if let Outcome::Ok(expected) = &case.expect {
            case.expect = Outcome::Ok(without_marks(expected.clone()));
        }
    }
    let report = sb_replay::replay(&cases, |case| {
        let input = case.input.clone();
        Outcome::Ok(
            sb_rt::run(async move {
                sb_rt::use_virtual_time();
                turns(input).await
            })
            .unwrap(),
        )
    });
    assert!(report.failed == 0, "{report}");
}
