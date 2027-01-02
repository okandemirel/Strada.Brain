//! Runs one recorded case on the port, and writes what came back as the original's objects.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::agent_core::events::agent_event::*;
use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
use sb_contracts::agents::agent_state::*;
use sb_contracts::agents::multi::agent_types::*;
use sb_contracts::agents::multi::delegation::delegation_types::*;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::*;
use sb_contracts::agents::supervisor::supervisor_types::*;
use sb_contracts::agents::tools::tool_core_interface::*;
use sb_contracts::agents::tools::tool_input::*;
use sb_contracts::agents::tools::tool_interface::*;
use sb_contracts::channels::attachment_rejection::*;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelInteractive, IChannelRichMessaging, IChannelSender,
    IChannelStreaming, SendMarkdownOptions, send_channel_notice, supports_interactivity,
    supports_rich_messaging,
};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::channel_messages_interface::*;
use sb_contracts::channels::confirmation_payload::*;
use sb_contracts::core::tool_registry_types::ToolCategories;
use sb_contracts::tasks::types::*;
use sb_contracts::types::index as types;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, assert_replay, number};
use sb_rt::{start, yield_now};

pub fn fixture(name: &str) {
    let temp = sb_replay::TempDir::new().unwrap();
    let log = format!("{}/replay.log", temp.path());
    sb_log::create_logger("warn", &log).unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-contracts/W1-CT1")
        .join(name);
    assert_replay(&path, run);
}

/// The value an input stands for: `{"$js": ...}` marks what JSON cannot write.
fn decode(value: &Value) -> Value {
    match value {
        Value::Object(o) => match o.get("$js").and_then(Value::as_str) {
            Some(mark) if o.len() == 1 => match mark.to_utf8().unwrap().as_str() {
                "undefined" => Value::Undefined,
                "NaN" => Value::Number(f64::NAN),
                "Infinity" => Value::Number(f64::INFINITY),
                "-Infinity" => Value::Number(f64::NEG_INFINITY),
                "-0" => Value::Number(-0.0),
                other => panic!("unknown mark {other}"),
            },
            _ => Value::Object(o.iter().map(|(k, v)| (k.clone(), decode(v))).collect()),
        },
        Value::Array(items) => Value::Array(items.iter().map(decode).collect()),
        other => other.clone(),
    }
}

fn js(value: &Value) -> JsString {
    match value {
        Value::String(s) => s.clone(),
        other => panic!("not a string: {other:?}"),
    }
}

fn text(value: &Value) -> String {
    js(value).to_utf8().unwrap()
}

fn num(value: &Value) -> f64 {
    match value {
        Value::Number(n) => *n,
        other => panic!("not a number: {other:?}"),
    }
}

fn as_object(value: &Value) -> Object {
    match value {
        Value::Object(o) => o.clone(),
        other => panic!("not an object: {other:?}"),
    }
}

fn as_array(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items.clone(),
        other => panic!("not an array: {other:?}"),
    }
}

fn get(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or(Value::Undefined)
}

fn obj(properties: Vec<(&str, Value)>) -> Value {
    Value::Object(properties.into_iter().collect::<Object>())
}

fn str_value(s: &str) -> Value {
    Value::String(s.into())
}

fn list<T>(items: impl IntoIterator<Item = T>, each: impl FnMut(T) -> Value) -> Value {
    Value::Array(items.into_iter().map(each).collect())
}

fn state_value(state: &AgentState) -> Value {
    let strings = |items: &[JsString]| list(items, |s| Value::String(s.clone()));
    obj(vec![
        ("phase", str_value(state.phase.as_str())),
        (
            "taskDescription",
            Value::String(state.task_description.clone()),
        ),
        ("iteration", number(state.iteration)),
        (
            "consequentialStepCount",
            number(state.consequential_step_count.unwrap()),
        ),
        (
            "plan",
            state.plan.clone().map_or(Value::Null, Value::String),
        ),
        ("stepResults", list(&state.step_results, |_| Value::Null)),
        ("failedApproaches", strings(&state.failed_approaches)),
        ("reflectionCount", number(state.reflection_count)),
        (
            "lastReflection",
            state
                .last_reflection
                .clone()
                .map_or(Value::Null, Value::String),
        ),
        ("consecutiveErrors", number(state.consecutive_errors)),
        ("learnedInsights", strings(&state.learned_insights)),
        (
            "reflectionOverrideCount",
            number(state.reflection_override_count),
        ),
        (
            "loopDetectionBlocked",
            Value::Bool(state.loop_detection_blocked),
        ),
    ])
}

fn refusal(
    result: &sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult,
) -> Value {
    obj(vec![
        ("content", Value::String(result.content.clone())),
        ("isError", Value::Bool(result.is_error.unwrap())),
    ])
}

fn field(
    result: Result<JsString, sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult>,
) -> Value {
    match result {
        Ok(value) => obj(vec![
            ("ok", Value::Bool(true)),
            ("value", Value::String(value)),
        ]),
        Err(error) => obj(vec![("ok", Value::Bool(false)), ("error", refusal(&error))]),
    }
}

fn tool_meta(m: &ToolMetadata) -> Value {
    obj(vec![
        ("name", str_value(&m.name)),
        ("description", str_value(&m.description)),
        ("category", str_value(m.category.as_str())),
        ("riskLevel", str_value(m.risk_level.as_str())),
        ("isReadOnly", Value::Bool(m.is_read_only)),
        ("requiresConfirmation", Value::Bool(m.requires_confirmation)),
    ])
}

type Log = Rc<RefCell<Vec<Value>>>;

struct Tool {
    has_property: bool,
    method: String,
    calls: Log,
}

fn meta_named(name: &str) -> ToolMetadata {
    ToolMetadata {
        name: name.to_owned(),
        description: "d".to_owned(),
        category: ToolCategory::File,
        risk_level: ToolRiskLevel::Safe,
        is_read_only: true,
        requires_confirmation: false,
        examples: None,
        version: None,
        author: None,
        dependencies: None,
        tags: None,
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Tool {
    fn name(&self) -> String {
        "orig".to_owned()
    }
    fn description(&self) -> String {
        "what it does".to_owned()
    }
    fn input_schema(&self) -> Object {
        [
            ("type", str_value("object")),
            ("properties", Value::Object(Object::new())),
        ]
        .into_iter()
        .collect()
    }
    async fn execute(
        &self,
        _input: Object,
        _context: ToolContext,
    ) -> Result<sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult, AppError>
    {
        self.calls
            .borrow_mut()
            .push(str_value(&format!("execute on {}", self.name())));
        Ok(Default::default())
    }
}

impl ITool for Tool {
    fn metadata(&self) -> Option<ToolMetadata> {
        self.has_property.then(|| meta_named("from property"))
    }
    fn get_metadata(&self) -> Result<Option<ToolMetadata>, AppError> {
        if self.method == "none" {
            return Ok(None);
        }
        self.calls.borrow_mut().push(str_value("getMetadata"));
        match self.method.as_str() {
            "throws" => Err(AppError::new("no")),
            "value" => Ok(Some(meta_named("from method"))),
            _ => Ok(None),
        }
    }
}

fn metadata_case(input: &Value) -> Value {
    let calls: Log = Rc::default();
    let tool: Rc<dyn ITool> = Rc::new(Tool {
        has_property: get(input, "property") == Value::Bool(true),
        method: text(&get(input, "method")),
        calls: calls.clone(),
    });
    let read = match get_tool_metadata(tool.as_ref()) {
        Ok(found) => found.as_ref().map_or(Value::Null, tool_meta),
        Err(e) => obj(vec![("threw", str_value(&e.message))]),
    };
    let copy = namespace_runtime_tool(tool, "ns.orig");
    let run = copy.clone();
    sb_rt::run(async move {
        run.execute(Object::new(), ToolContext::default())
            .await
            .unwrap();
    })
    .unwrap();
    obj(vec![
        ("read", read),
        (
            "copy",
            obj(vec![
                ("name", str_value(&copy.name())),
                ("description", str_value(&copy.description())),
                ("inputSchema", Value::Object(copy.input_schema())),
                ("isPlugin", Value::Bool(copy.is_plugin() == Some(true))),
                (
                    "metadata",
                    get_tool_metadata(copy.as_ref())
                        .unwrap()
                        .as_ref()
                        .map_or(Value::Null, tool_meta),
                ),
            ]),
        ),
        ("calls", Value::Array(calls.borrow().clone())),
    ])
}

/// A channel with whichever methods the mask names.
struct Masked(u32);

#[async_trait::async_trait(?Send)]
impl IChannelStreaming for Masked {
    async fn start_streaming_message(&self, _: &str) -> Result<Option<String>, AppError> {
        Ok(None)
    }
    async fn update_streaming_message(
        &self,
        _: &str,
        _: &str,
        _: &JsString,
    ) -> Result<(), AppError> {
        Ok(())
    }
    async fn finalize_streaming_message(
        &self,
        _: &str,
        _: &str,
        _: &JsString,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelRichMessaging for Masked {
    async fn send_typing_indicator(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    async fn send_attachment(&self, _: &str, _: Attachment) -> Result<(), AppError> {
        Ok(())
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Masked {
    async fn request_confirmation(&self, _: ConfirmationRequest) -> Result<JsString, AppError> {
        Ok(JsString::new())
    }
}

impl Channel for Masked {
    fn streaming(&self) -> Option<&dyn IChannelStreaming> {
        (self.0 & 7 == 7).then_some(self as &dyn IChannelStreaming)
    }
    fn rich_messaging(&self) -> Option<&dyn IChannelRichMessaging> {
        (self.0 & 24 == 24).then_some(self as &dyn IChannelRichMessaging)
    }
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        (self.0 & 32 == 32).then_some(self as &dyn IChannelInteractive)
    }
}

struct Sender {
    system: bool,
    calls: Log,
}

impl Sender {
    fn sent(&self, how: &str, chat: &str, message: &JsString) {
        self.calls.borrow_mut().push(Value::Array(vec![
            str_value(how),
            str_value(chat),
            Value::String(message.clone()),
        ]));
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Sender {
    async fn send_text(&self, chat_id: &str, message: &JsString) -> Result<(), AppError> {
        self.sent("sendText", chat_id, message);
        Ok(())
    }
    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn send_system_message<'a>(
        &'a self,
        chat_id: &'a str,
        message: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<(), AppError>>> {
        self.system.then(|| {
            Box::pin(async move {
                self.sent("sendSystemMessage", chat_id, message);
                Ok(())
            }) as LocalFuture<'a, Result<(), AppError>>
        })
    }
}

fn notice_case(system: bool) -> Value {
    let calls: Log = Rc::default();
    let sender = Sender {
        system,
        calls: calls.clone(),
    };
    sb_rt::run(async move {
        send_channel_notice(&sender, "c1", &"text".into())
            .await
            .unwrap();
    })
    .unwrap();
    Value::Array(calls.borrow().clone())
}

struct Provider {
    streaming: bool,
    has_stream: bool,
    behaviour: String,
    log: Log,
}

impl Provider {
    fn called(
        &self,
        which: &str,
        system: &JsString,
        messages: &[ConversationMessage],
        tools: usize,
        options: Option<ProviderCallOptions>,
    ) {
        let messages = list(messages, |m| match m {
            ConversationMessage::User(user) => match &user.content {
                UserContent::Text(t) => obj(vec![
                    ("role", str_value(m.role())),
                    ("content", Value::String(t.clone())),
                ]),
                UserContent::Blocks(_) => Value::Null,
            },
            ConversationMessage::Assistant(_) => Value::Null,
        });
        self.log.borrow_mut().push(Value::Array(vec![
            str_value(which),
            Value::String(system.clone()),
            messages,
            number(tools as f64),
            options
                .and_then(|o| o.max_tokens)
                .map_or(Value::Null, number),
        ]));
    }

    async fn reply(
        &self,
        which: &str,
        on_chunk: Option<StreamCallback>,
    ) -> Result<ProviderResponse, AppError> {
        if self.behaviour == "after a tick" {
            yield_now().await;
        }
        if self.behaviour == "fails" {
            return Err(AppError::new(format!("{which} failed")));
        }
        if let Some(on_chunk) = on_chunk {
            on_chunk(JsString::new());
            on_chunk(JsString::from_units(vec![0x68, 0x65, 0xd83d]));
            on_chunk(JsString::from_units(vec![0xde00, 0x79]));
        }
        let reply = if self.behaviour == "empty" {
            String::new()
        } else {
            format!("{which} text")
        };
        Ok(ProviderResponse {
            text: reply.as_str().into(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage::default()),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Provider {
    fn name(&self) -> String {
        "p".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: self.streaming,
            ..Default::default()
        }
    }
    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.called("chat", system_prompt, &messages, tools.len(), options);
        self.reply("chat", None).await
    }
    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        if self.has_stream { Some(self) } else { None }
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
        self.called("chatStream", system_prompt, &messages, tools.len(), options);
        self.reply("chatStream", Some(on_chunk)).await
    }
}

fn stream_case(input: &Value) -> Value {
    let log: Log = Rc::default();
    let provider: Rc<dyn IAIProvider> = Rc::new(Provider {
        streaming: get(input, "streaming") == Value::Bool(true),
        has_stream: get(input, "hasStream") == Value::Bool(true),
        behaviour: text(&get(input, "behaviour")),
        log: log.clone(),
    });
    let mode = match get(input, "mode") {
        Value::Bool(streaming) => Some(StreamOrChatMode {
            streaming: Some(streaming),
        }),
        _ => None,
    };
    let supports = supports_streaming(provider.clone()).is_some();
    let seen = log.clone();
    sb_rt::run(async move {
        let options = ProviderCallOptions {
            max_tokens: Some(7.0),
            ..Default::default()
        };
        let call = start(stream_or_chat_text(
            provider,
            "sys".into(),
            "hi".into(),
            Some(options),
            mode,
        ));
        let done = seen.clone();
        let call = start(async move {
            let entry = match call.await {
                Ok(r) => vec![str_value("done"), Value::String(r.text)],
                Err(e) => vec![str_value("threw"), str_value(&e.message)],
            };
            done.borrow_mut().push(Value::Array(entry));
        });
        let ticks = start(async move {
            for i in 0..6 {
                seen.borrow_mut().push(str_value(&format!("tick {i}")));
                yield_now().await;
            }
        });
        call.await;
        ticks.await;
    })
    .unwrap();
    obj(vec![
        ("supports", Value::Bool(supports)),
        ("log", Value::Array(log.borrow().clone())),
    ])
}

fn progress_value(update: &TaskProgressUpdate) -> Value {
    match update {
        TaskProgressUpdate::Text(t) => Value::String(t.clone()),
        TaskProgressUpdate::Signal(s) => {
            let mut out = Object::new();
            out.insert("kind", str_value(s.kind.as_str()));
            out.insert("message", Value::String(s.message.clone()));
            if let Some(summary) = &s.user_summary {
                out.insert("userSummary", Value::String(summary.clone()));
            }
            if let Some(files) = &s.files {
                out.insert("files", list(files, |f| str_value(f)));
            }
            Value::Object(out)
        }
    }
}

fn progress_signal(value: &Value) -> TaskProgressSignal {
    TaskProgressSignal {
        kind: TaskProgressKind::parse(&text(&get(value, "kind"))).unwrap(),
        message: js(&get(value, "message")),
        user_summary: value.get("userSummary").map(js),
        reason: None,
        files: value
            .get("files")
            .map(|files| as_array(files).iter().map(text).collect()),
        tool_names: None,
        delegation_type: None,
    }
}

fn event(body: &Value) -> AgentEvent {
    let s = |key: &str| text(&get(body, key));
    let j = |key: &str| js(&get(body, key));
    let n = |key: &str| num(&get(body, key));
    let b = |key: &str| get(body, key) == Value::Bool(true);
    let phase = |key: &str| AgentPhase::parse(&s(key)).unwrap();
    use EmittableEvent as E;
    let body = match s("type").as_str() {
        "run.started" => E::RunStarted {
            prompt: j("prompt"),
            mode: s("mode"),
        },
        "run.ending" => E::RunEnding {
            reason: s("reason"),
        },
        "run.ended" => E::RunEnded {
            status: TerminalStatus::parse(&s("status")).unwrap(),
        },
        "step.started" => E::StepStarted {
            step: n("step"),
            phase: phase("phase"),
        },
        "step.completed" => E::StepCompleted {
            step: n("step"),
            phase: phase("phase"),
        },
        "phase.changed" => E::PhaseChanged {
            from: phase("from"),
            to: phase("to"),
        },
        "epoch.rolled" => E::EpochRolled { epoch: n("epoch") },
        "backoff" => E::Backoff {
            ms: n("ms"),
            reason: s("reason"),
        },
        "intent.ack" => E::IntentAck {
            summary: j("summary"),
        },
        "model.call.started" => E::ModelCallStarted {
            provider: s("provider"),
            model: None,
            streaming: b("streaming"),
        },
        "model.delta" => E::ModelDelta {
            channel: ModelDeltaChannel::parse(&s("channel")).unwrap(),
            text: j("text"),
        },
        "model.tool_call" => E::ModelToolCall {
            tool_name: s("toolName"),
            tool_call_id: s("toolCallId").into(),
        },
        "model.call.finished" => E::ModelCallFinished {
            stop_reason: StopReason::parse(&s("stopReason")).unwrap(),
            empty: b("empty"),
            usage: None,
        },
        "tool.started" => E::ToolStarted {
            tool_name: s("toolName"),
            tool_call_id: s("toolCallId").into(),
        },
        "tool.finished" => E::ToolFinished {
            tool_name: s("toolName"),
            tool_call_id: s("toolCallId").into(),
            success: b("success"),
            error_category: None,
            touched_files: None,
        },
        "narrative" => E::Narrative {
            signal: progress_signal(&get(body, "signal")),
        },
        "heartbeat" => E::Heartbeat {
            source: HeartbeatSource::parse(&s("source")).unwrap(),
        },
        "ask_user" => E::AskUser {
            question: j("question"),
            visible_text: j("visibleText"),
        },
        "show_plan" => E::ShowPlan {
            visible_text: j("visibleText"),
        },
        "error" => E::Error {
            message: j("message"),
            category: None,
            cancel_reason: None,
        },
        "capability" => E::Capability {
            message: j("message"),
        },
        other => panic!("unknown event {other}"),
    };
    AgentEvent {
        base: AgentEventBase {
            run_id: "r".to_owned(),
            seq: 1.0,
            ts: 2.0,
            parent_run_id: None,
        },
        body,
    }
}

fn delegation_type(t: &DelegationTypeConfig) -> Value {
    obj(vec![
        ("name", str_value(&t.name)),
        ("tier", str_value(t.tier.as_str())),
        ("timeoutMs", number(t.timeout_ms)),
        ("maxIterations", number(t.max_iterations)),
    ])
}

fn constants() -> Value {
    let names = |items: &[&str]| list(items, |s| str_value(s));
    obj(vec![
        (
            "delegationTypes",
            list(DEFAULT_DELEGATION_TYPES.iter(), delegation_type),
        ),
        (
            "escalation",
            list(ESCALATION_CHAIN, |t| str_value(t.as_str())),
        ),
        (
            "categories",
            list(ToolCategories::ENTRIES, |(k, v)| {
                Value::Array(vec![str_value(k), str_value(v.as_str())])
            }),
        ),
        ("maxText", number(MAX_INCOMING_TEXT_LENGTH as f64)),
        ("keepText", number(INBOUND_TEXT_KEEP_LENGTH as f64)),
        ("notAnswered", str_value(CONFIRMATION_NOT_ANSWERED)),
        ("downloadFailed", str_value(ATTACHMENT_DOWNLOAD_FAILED)),
        ("mismatch", str_value(ATTACHMENT_CONTENT_MISMATCH)),
        ("daemonChannel", str_value(DAEMON_RUN_CHANNEL)),
        ("goalChannel", str_value(GOAL_RUN_CHANNEL)),
        ("systemChannels", names(&SYSTEM_RUN_CHANNELS)),
        ("statuses", list(TaskStatus::ALL, |s| str_value(s.as_str()))),
        ("active", list(ACTIVE_STATUSES, |s| str_value(s.as_str()))),
        (
            "terminal",
            list(TERMINAL_STATUSES, |s| str_value(s.as_str())),
        ),
        ("phases", list(AgentPhase::ALL, |p| str_value(p.as_str()))),
    ])
}

fn shapes() -> Value {
    let kind = |k: &str, rest: Option<(&str, Value)>| {
        let mut out = vec![("kind", str_value(k))];
        out.extend(rest);
        obj(out)
    };
    let ok = types::ok::<_, String>(1.0);
    let err = types::err::<f64, _>("e");
    obj(vec![
        (
            "ok",
            ok.map_or(Value::Null, |v| kind("ok", Some(("value", number(v))))),
        ),
        (
            "err",
            err.err()
                .map_or(Value::Null, |e| kind("err", Some(("error", str_value(e))))),
        ),
        (
            "isOk",
            Value::Array(vec![
                Value::Bool(types::is_ok(&types::ok::<_, String>(1))),
                Value::Bool(types::is_ok(&types::err::<f64, _>("e"))),
            ]),
        ),
        (
            "some",
            types::some(1.0).map_or(Value::Null, |v| kind("some", Some(("value", number(v))))),
        ),
        (
            "none",
            types::none::<f64>().map_or_else(|| kind("none", None), number),
        ),
        (
            "isSome",
            Value::Array(vec![
                Value::Bool(types::is_some(&types::some(0))),
                Value::Bool(types::is_some(&types::none::<u8>())),
            ]),
        ),
        ("brand", str_value(types::create_brand("id", "ChatId"))),
        ("duration", number(types::duration_ms(-1.5))),
    ])
}

fn warned(before: usize) -> Value {
    list(
        sb_log::get_log_ring_buffer().into_iter().skip(before),
        |entry| {
            Value::Array(vec![
                Value::String(entry.message),
                entry.meta.map_or(Value::Undefined, Value::Object),
            ])
        },
    )
}

/// A long run of one letter is written by its length.
fn folded(value: &JsString) -> JsString {
    let units = value.units();
    let mut out = JsString::new();
    let mut i = 0;
    while i < units.len() {
        let u = units[i];
        let run = units[i..].iter().take_while(|&&v| v == u).count();
        if run >= 100 && (u == u16::from(b'x') || u == u16::from(b'y')) {
            out.push_str(&format!("<{} {run}>", char::from(u as u8)));
        } else {
            out.push(&JsString::from_units(units[i..i + run].to_vec()));
        }
        i += run;
    }
    out
}

fn run(case: &Case) -> Outcome {
    let input = decode(&case.input);
    let value = match case.op.as_str() {
        "constants" => constants(),
        "transition" => {
            let from = AgentPhase::parse(&text(&get(&input, "from"))).unwrap();
            let to = AgentPhase::parse(&text(&get(&input, "to"))).unwrap();
            let state = AgentState {
                phase: from,
                ..create_initial_state("t".into())
            };
            match transition_phase(&state, to) {
                Ok(next) => obj(vec![
                    ("can", Value::Bool(can_transition(from, to))),
                    ("state", state_value(&next)),
                ]),
                Err(e) => return Outcome::error("Error", e.to_string()),
            }
        }
        "initial" => state_value(&create_initial_state(js(&input))),
        "target" => {
            let object = match &input {
                Value::Object(o) => Some(o),
                _ => None,
            };
            step_target_path(object).map_or(Value::Null, Value::String)
        }
        "signature" => str_value(&step_input_signature(Some(&input)).unwrap()),
        "deepSignature" => {
            let mut deep = Value::Number(1.0);
            for _ in 0..num(&input) as usize {
                deep = Value::Array(vec![deep]);
            }
            let result = step_input_signature(Some(&deep));
            // Dropping so deep a value by recursion would overflow the test's stack.
            std::mem::forget(deep);
            match result {
                Ok(signature) => str_value(&signature),
                Err(sb_contracts::ContractError::Js(_)) => {
                    obj(vec![("threw", str_value("RangeError"))])
                }
                Err(other) => panic!("{other}"),
            }
        }
        "agentKey" => str_value(&resolve_agent_key(
            &text(&get(&input, "channelType")).as_str().into(),
            &text(&get(&input, "id")),
        )),
        "catalogVersion" => {
            let provider = text(&get(&input, "provider"));
            let model = input.get("model").map(text);
            str_value(&create_catalog_version(&CatalogSnapshotVersion {
                provider: &provider,
                model: model.as_deref(),
                updated_at: input.get("updatedAt").map(num),
                stale: get(&input, "stale") == Value::Bool(true),
                degraded: get(&input, "degraded") == Value::Bool(true),
            }))
        }
        "conversationKey" => str_value(&get_task_conversation_key(
            &text(&get(&input, "chatId")),
            &text(&get(&input, "channelType")),
            input.get("conversationId").map(text).as_deref(),
        )),
        "idShapes" => {
            let hex = |s: &str| {
                s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            };
            let task = generate_task_id().unwrap();
            let task = task
                .strip_prefix("task_")
                .is_some_and(|h| sb_js::len16(h) == 8 && hex(h));
            let agent = create_agent_id().unwrap();
            let parts: Vec<&str> = agent.split('-').collect();
            let agent = parts.iter().map(|p| sb_js::len16(p)).eq([8, 4, 4, 4, 12])
                && parts.iter().all(|p| hex(p))
                && parts[2].starts_with('4')
                && parts[3].starts_with(['8', '9', 'a', 'b']);
            obj(vec![
                ("task", Value::Bool(task)),
                ("agent", Value::Bool(agent)),
            ])
        }
        "integerArg" => {
            let object = as_object(&get(&input, "input"));
            match integer_arg(&object, &text(&get(&input, "name"))) {
                Ok(n) => obj(vec![
                    ("ok", Value::Bool(true)),
                    ("value", n.map_or(Value::Undefined, number)),
                ]),
                Err(e) => obj(vec![("ok", Value::Bool(false)), ("error", str_value(&e))]),
            }
        }
        "require" => {
            let object = as_object(&get(&input, "input"));
            let name = text(&get(&input, "name"));
            let preview = summarize_input(&object);
            obj(vec![
                ("preview", Value::String(preview.clone())),
                ("string", field(require_string(&object, &name, &preview))),
                (
                    "nonEmpty",
                    field(require_non_empty_string(&object, &name, &preview)),
                ),
            ])
        }
        "summary" => {
            let object = as_object(&input);
            Value::String(summarize_input(&object))
        }
        "metadata" => metadata_case(&input),
        "rejected" => {
            let files = as_array(&input);
            let files: Vec<_> = files
                .iter()
                .map(|f| RejectedAttachment {
                    name: js(&get(f, "name")),
                    reason: js(&get(f, "reason")),
                })
                .collect();
            Value::String(rejected_attachments_reply(&files))
        }
        "capabilities" => {
            let channel = Masked(num(&input) as u32);
            let channel = Some(&channel as &dyn Channel);
            obj(vec![
                (
                    "streaming",
                    Value::Bool(
                        sb_contracts::channels::channel_core_interface::supports_streaming(channel)
                            .is_some(),
                    ),
                ),
                (
                    "rich",
                    Value::Bool(supports_rich_messaging(channel).is_some()),
                ),
                (
                    "interactive",
                    Value::Bool(supports_interactivity(channel).is_some()),
                ),
            ])
        }
        "notice" => notice_case(input == Value::Bool(true)),
        "limit" => {
            let mut message =
                JsString::from("x".repeat(num(&get(&input, "head")) as usize).as_str());
            message.push(&js(&get(&input, "mid")));
            message.push_str(&"y".repeat(num(&get(&input, "rest")) as usize));
            let before = sb_log::get_log_ring_buffer().len();
            let out = limit_incoming_text(&message);
            obj(vec![
                ("out", Value::String(folded(&out))),
                ("warned", warned(before)),
            ])
        }
        "shortId" => str_value(&short_confirmation_id(&text(&input))),
        "encode" => str_value(&encode_confirmation_choice(
            &text(&get(&input, "id")),
            num(&get(&input, "index")),
        )),
        "decode" => decode_confirmation_choice(&text(&input)).map_or(Value::Null, |c| {
            obj(vec![
                ("confirmId", str_value(&c.confirm_id)),
                ("index", number(c.index)),
            ])
        }),
        "optionAt" => {
            let options = as_array(&get(&input, "options"));
            confirmation_option_at(&options, num(&get(&input, "index")))
                .cloned()
                .unwrap_or(Value::Null)
        }
        "fit" => Value::String(fit_text(
            &js(&get(&input, "text")),
            num(&get(&input, "max")),
        )),
        "progress" => {
            let event = event(&input);
            let visible = is_visible_content(&event);
            let progress = agent_event_to_task_progress(ProgressInput::Event(Box::new(event)));
            obj(vec![
                ("progress", progress_value(&progress)),
                ("visible", Value::Bool(visible)),
            ])
        }
        "passThrough" => {
            let update = match &input {
                Value::String(s) => TaskProgressUpdate::Text(s.clone()),
                other => TaskProgressUpdate::Signal(progress_signal(other)),
            };
            progress_value(&agent_event_to_task_progress(ProgressInput::Update(update)))
        }
        "shapes" => shapes(),
        "hasToolCalls" => Value::Bool(has_tool_calls(&AssistantMessage {
            content: JsString::new(),
            tool_calls: match &input {
                Value::Array(calls) => Some(
                    calls
                        .iter()
                        .map(|call| ToolCall {
                            id: text(&get(call, "id")).into(),
                            name: text(&get(call, "name")).into(),
                            input: as_object(&get(call, "input")).into(),
                            provider_metadata: None,
                        })
                        .collect(),
                ),
                _ => None,
            },
            stop_reason: None,
        })),
        "stream" => stream_case(&input),
        other => panic!("unknown op {other}"),
    };
    Outcome::Ok(value)
}
