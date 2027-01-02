//! Replays the scripts `rust/fixtures/sb-testkit/W8-KIT1/record.ts` ran on the original doubles.
#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::rc::Rc;

use sb_budget::agents::providers::billed_call::{
    OwnerlessBilling, ProviderCallBilling, RunBilling, billed_chat, billed_stream_or_chat_text,
};
use sb_budget::budget::budget_types::BudgetSource;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    AssistantMessage, ConversationMessage, MessageContent, ProviderResponse, StopReason,
    TokenUsage, ToolCall, ToolDefinition, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, IStreamingProvider};
use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolExecutionResult};
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelRichMessaging, IChannelSender,
    IChannelStreaming, MessageHandler, supports_interactivity, supports_rich_messaging,
    supports_streaming,
};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage,
};
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_contracts::vault::vault_interface::{IVault, VaultQuery};
use sb_js::JsString;
use sb_js::json::{Object, Value, parse_js};
use sb_net::net::{Fetch, RequestInit};
use sb_replay::{Case, Outcome, load_here, to_number};
use sb_retrieval::vault::embedding_adapter::{EmbeddingProvider, VectorStore};
use sb_rt::{date_now, set_immediate, start, yield_now};
use sb_security::security::browser_security::FetchBody;
use sb_testkit::dashboard::test_support::mock_http::*;
use sb_testkit::test_helpers::{
    ResponseOverrides, ToolResultOverrides, create_fake_embedding, create_fake_vault,
    create_fake_vector_store, create_mock_channel, create_mock_tool, create_tool_context,
    make_goal_tree, make_identity_state,
};
use sb_testkit::tests::helpers::campaign_billing_assertions::{
    BilledCall, UNMEASURED_WARNING, expect_billed_as_campaign_work,
};
use sb_testkit::tests::helpers::mock_channel::*;
use sb_testkit::tests::helpers::mock_provider::{
    CapturedToolResult, MockAiProvider, MockProviderConfig, MockResponse, PartialResponse,
    create_mock_provider,
};
use sb_testkit::tests::helpers::usage_ledger_harness::{
    BookedCost, ScriptedProvider, ScriptedReply, install_usage_ledger_harness, scripted_provider,
    usage,
};
use sb_testkit::tests::helpers::{fake_key, local_fixtures, permission_faults, probe_endpoint};
use sb_testkit::tests::integration::nunit_results::parse_test_run;

const T0: f64 = 1_800_000_000_000.0;

type Log = Rc<RefCell<Vec<Value>>>;

fn say(log: &Log, entry: impl IntoIterator<Item = Value>) {
    log.borrow_mut()
        .push(Value::Array(entry.into_iter().collect()));
}

fn obj<const N: usize>(entries: [(&str, Value); N]) -> Value {
    sb_replay::object(entries)
}

fn list(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

/// An object without the members that are absent.
fn present(entries: Vec<(&str, Option<Value>)>) -> Value {
    let mut out = Object::new();
    for (key, value) in entries {
        if let Some(value) = value {
            out.insert(key, value);
        }
    }
    Value::Object(out)
}

fn text(value: &Value) -> JsString {
    value.as_str().cloned().unwrap_or_default()
}

fn field(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or(Value::Undefined)
}

fn given(value: &Value, key: &str) -> Option<Value> {
    value.get(key).cloned().filter(|v| *v != Value::Undefined)
}

fn s(value: &Value, key: &str) -> String {
    text(&field(value, key)).to_string_lossy()
}

fn js(value: &Value, key: &str) -> JsString {
    text(&field(value, key))
}

fn flag(value: &Value, key: &str) -> Option<bool> {
    given(value, key).and_then(|v| v.as_bool())
}

fn array(value: &Value, key: &str) -> Vec<Value> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(<[Value]>::to_vec)
        .unwrap_or_default()
}

fn failed(error: &AppError) -> Value {
    obj([("error", error.message.as_str().into())])
}

// ---- reading the script ----

fn usage_of(value: &Value) -> TokenUsage {
    TokenUsage {
        input_tokens: to_number(&field(value, "inputTokens")),
        output_tokens: to_number(&field(value, "outputTokens")),
        total_tokens: to_number(&field(value, "totalTokens")),
        ..TokenUsage::default()
    }
}

fn tool_call_of(value: &Value) -> ToolCall {
    ToolCall {
        id: field(value, "id"),
        name: s(value, "name").into(),
        input: field(value, "input"),
        provider_metadata: None,
    }
}

fn calls_of(value: &Value, key: &str) -> Vec<ToolCall> {
    array(value, key).iter().map(tool_call_of).collect()
}

fn partial_of(value: &Value) -> PartialResponse {
    PartialResponse {
        text: given(value, "text").map(|v| text(&v)),
        tool_calls: given(value, "toolCalls").map(|_| calls_of(value, "toolCalls")),
        stop_reason: given(value, "stopReason")
            .map(|v| StopReason::parse(&text(&v).to_string_lossy()).unwrap()),
        usage: given(value, "usage").map(|v| usage_of(&v)),
    }
}

fn block_of(value: &Value) -> MessageContent {
    match s(value, "type").as_str() {
        "tool_result" => MessageContent::ToolResult {
            tool_use_id: field(value, "tool_use_id"),
            content: js(value, "content"),
            is_error: flag(value, "is_error"),
        },
        _ => MessageContent::Text {
            text: js(value, "text"),
        },
    }
}

fn message_of(value: &Value) -> ConversationMessage {
    if s(value, "role") == "assistant" {
        return ConversationMessage::Assistant(AssistantMessage {
            content: js(value, "content"),
            tool_calls: None,
            stop_reason: None,
        });
    }
    ConversationMessage::User(UserMessage {
        content: match &field(value, "content") {
            Value::Array(blocks) => UserContent::Blocks(blocks.iter().map(block_of).collect()),
            other => UserContent::Text(text(other)),
        },
    })
}

fn tool_of(value: &Value) -> ToolDefinition {
    ToolDefinition {
        name: s(value, "name"),
        description: s(value, "description"),
        input_schema: value
            .get("input_schema")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
    }
}

fn turn(step: &Value) -> (JsString, Vec<ConversationMessage>, Vec<ToolDefinition>) {
    (
        js(step, "system"),
        array(step, "messages").iter().map(message_of).collect(),
        array(step, "tools").iter().map(tool_of).collect(),
    )
}

// ---- writing what came back ----

fn usage_value(u: &TokenUsage) -> Value {
    obj([
        ("inputTokens", u.input_tokens.into()),
        ("outputTokens", u.output_tokens.into()),
        ("totalTokens", u.total_tokens.into()),
    ])
}

fn call_value(c: &ToolCall) -> Value {
    obj([
        ("id", c.id.clone()),
        ("name", c.name.as_str().into()),
        ("input", c.input.clone()),
    ])
}

fn response_value(
    body: &JsString,
    calls: &[ToolCall],
    stop: StopReason,
    usage: &TokenUsage,
) -> Value {
    obj([
        ("text", body.clone().into()),
        ("toolCalls", list(calls.iter().map(call_value))),
        ("stopReason", stop.as_str().into()),
        ("usage", usage_value(usage)),
    ])
}

fn reply_value(r: &ProviderResponse) -> Value {
    present(vec![
        ("text", Some(r.text.clone().into())),
        ("toolCalls", Some(list(r.tool_calls.iter().map(call_value)))),
        ("stopReason", Some(r.stop_reason.as_str().into())),
        ("usage", r.usage.as_ref().map(usage_value)),
    ])
}

fn block_value(b: &MessageContent) -> Value {
    match b {
        MessageContent::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => present(vec![
            ("type", Some("tool_result".into())),
            ("tool_use_id", Some(tool_use_id.clone())),
            ("content", Some(content.clone().into())),
            ("is_error", is_error.map(Value::from)),
        ]),
        MessageContent::Text { text } => {
            obj([("type", "text".into()), ("text", text.clone().into())])
        }
        other => panic!("no script has {other:?}"),
    }
}

fn message_value(m: &ConversationMessage) -> Value {
    let content = match m {
        ConversationMessage::User(UserMessage {
            content: UserContent::Text(t),
        }) => t.clone().into(),
        ConversationMessage::User(UserMessage {
            content: UserContent::Blocks(blocks),
        }) => list(blocks.iter().map(block_value)),
        ConversationMessage::Assistant(a) => a.content.clone().into(),
    };
    obj([("role", m.role().into()), ("content", content)])
}

fn tool_value(t: &ToolDefinition) -> Value {
    obj([
        ("name", t.name.as_str().into()),
        ("description", t.description.as_str().into()),
        ("input_schema", Value::Object(t.input_schema.clone())),
    ])
}

fn args_value(
    system: &JsString,
    messages: &[ConversationMessage],
    tools: &[ToolDefinition],
) -> [Value; 3] {
    [
        system.clone().into(),
        list(messages.iter().map(message_value)),
        list(tools.iter().map(tool_value)),
    ]
}

fn result_value(r: &CapturedToolResult) -> Value {
    obj([
        ("toolCallId", r.tool_call_id.clone()),
        ("name", r.name.as_str().into()),
        ("content", r.content.clone().into()),
        ("isError", r.is_error.into()),
    ])
}

/// `timed` of the recording script: what the call settled with, and on which microtask.
async fn timed(
    log: &Log,
    label: &'static str,
    call: impl std::future::Future<Output = Result<Value, AppError>> + 'static,
) {
    timed_call(log, label, async move { start(call).await }).await;
}

/// [`timed`] over what a call already returned: nothing lies between it and the waiter.
async fn timed_call(
    log: &Log,
    label: &'static str,
    returned: impl std::future::Future<Output = Result<Value, AppError>> + 'static,
) {
    let done = Rc::new(Cell::new(false));
    let running = start({
        let (log, done) = (log.clone(), done.clone());
        async move {
            match returned.await {
                Ok(value) => say(&log, [label.into(), "ok".into(), value]),
                Err(error) => say(&log, [label.into(), "threw".into(), failed(&error)]),
            }
            done.set(true);
        }
    });
    let ticker = start({
        let (log, done) = (log.clone(), done.clone());
        async move {
            let mut i = 1;
            while i <= 6 && !done.get() {
                yield_now().await;
                say(&log, ["tick".into(), f64::from(i).into()]);
                i += 1;
            }
        }
    });
    running.await;
    ticker.await;
}

fn chunk_log(log: &Log, index: Option<usize>) -> Rc<dyn Fn(JsString)> {
    let log = log.clone();
    Rc::new(move |chunk| {
        let mut entry = vec![Value::from("chunk")];
        entry.extend(index.map(|i| Value::from(i as f64)));
        entry.push(chunk.into());
        say(&log, entry);
    })
}

async fn chat_call(
    provider: Rc<MockAiProvider>,
    step: Value,
) -> Result<ProviderResponse, AppError> {
    let (system, messages, tools) = turn(&step);
    provider.chat(&system, messages, tools, None).await
}

async fn stream_call(
    provider: Rc<MockAiProvider>,
    step: Value,
    on_chunk: Rc<dyn Fn(JsString)>,
) -> Result<ProviderResponse, AppError> {
    let (system, messages, tools) = turn(&step);
    provider
        .chat_stream(&system, messages, tools, on_chunk, None)
        .await
}

fn queries(log: &Log, provider: &MockAiProvider, step: &Value) {
    say(
        log,
        [
            "toolCallInteractions".into(),
            list(
                provider
                    .get_tool_call_interactions()
                    .iter()
                    .map(|i| i.response.text.clone().into()),
            ),
        ],
    );
    say(
        log,
        [
            "allToolCalls".into(),
            list(provider.get_all_tool_calls().iter().map(call_value)),
        ],
    );
    say(
        log,
        [
            "toolResults".into(),
            list(provider.get_tool_results().iter().map(result_value)),
        ],
    );
    for name in array(step, "names") {
        let tool = text(&name).to_string_lossy();
        let found = provider.get_tool_result(&tool);
        say(
            log,
            [
                "toolResult".into(),
                name.clone(),
                found.as_ref().map_or(Value::Null, result_value),
            ],
        );
        match provider.assert_tool_called(&tool) {
            Ok(()) => say(log, ["asserted".into(), name]),
            Err(error) => say(log, ["asserted".into(), name, failed(&error.into())]),
        }
    }
}

async fn provider_script(input: Value) -> Value {
    let log: Log = Log::default();
    let config = field(&input, "config");
    let provider = create_mock_provider(MockProviderConfig {
        name: given(&config, "name").map(|v| text(&v).to_string_lossy()),
        streaming: flag(&config, "streaming"),
        default_response: given(&config, "defaultResponse").map(|v| partial_of(&v)),
    });
    let c = &provider.capabilities;
    say(
        &log,
        [
            "new".into(),
            provider.name.as_str().into(),
            obj([
                ("maxTokens", c.max_tokens.into()),
                ("streaming", c.streaming.into()),
                ("structuredStreaming", c.structured_streaming.into()),
                ("toolCalling", c.tool_calling.into()),
                ("vision", c.vision.into()),
                ("systemPrompt", c.system_prompt.into()),
            ]),
        ],
    );
    for step in array(&input, "steps") {
        match s(&step, "do").as_str() {
            "queue" => provider.queue_response(partial_of(&field(&step, "response"))),
            "queueMany" => {
                provider.queue_responses(array(&step, "responses").iter().map(partial_of));
            }
            "setDefault" => {
                provider.set_default_response(partial_of(&field(&step, "response")));
            }
            "handler" => {
                let (log, step) = (log.clone(), step.clone());
                let name = s(&step, "name");
                provider.register_response_handler(&s(&step, "name"), move |input| {
                    say(
                        &log,
                        [
                            "handler".into(),
                            name.as_str().into(),
                            input.system_prompt.clone().into(),
                        ],
                    );
                    if !input
                        .system_prompt
                        .to_string_lossy()
                        .contains(&s(&step, "when"))
                    {
                        return Ok(None);
                    }
                    if let Some(message) = given(&step, "throw") {
                        return Err(AppError::new(text(&message).to_string_lossy()));
                    }
                    let reply = partial_of(&field(&step, "reply"));
                    Ok(Some(MockResponse {
                        text: reply.text.unwrap(),
                        tool_calls: reply.tool_calls.unwrap(),
                        stop_reason: reply.stop_reason.unwrap(),
                        usage: reply.usage.unwrap(),
                    }))
                });
            }
            "chat" => {
                let call = chat_call(provider.clone(), step.clone());
                timed(
                    &log,
                    "chat",
                    async move { call.await.map(|r| reply_value(&r)) },
                )
                .await;
            }
            "stream" => {
                let call = stream_call(provider.clone(), step.clone(), chunk_log(&log, None));
                timed(&log, "stream", async move {
                    call.await.map(|r| reply_value(&r))
                })
                .await;
            }
            "together" => {
                let running: Vec<_> = array(&step, "calls")
                    .into_iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let (log, provider) = (log.clone(), provider.clone());
                        start(async move {
                            let done = if s(&c, "do") == "chat" {
                                start(chat_call(provider, c)).await
                            } else {
                                let chunks = chunk_log(&log, Some(i));
                                let mut c = c.clone();
                                if let Value::Object(o) = &mut c {
                                    o.insert("tools", Value::Array(Vec::new()));
                                }
                                start(stream_call(provider, c, chunks)).await
                            };
                            let value = match done {
                                Ok(r) => reply_value(&r),
                                Err(error) => failed(&error),
                            };
                            say(&log, ["settled".into(), (i as f64).into(), value]);
                        })
                    })
                    .collect();
                for task in running {
                    task.await;
                }
            }
            "rejectSpy" => {
                let error = AppError::new(s(&step, "message"));
                let once = flag(&step, "once") == Some(true);
                if s(&step, "spy") == "chat" {
                    if once {
                        provider.chat_spy.mock_resolved_value_once(Err(error));
                    } else {
                        provider.chat_spy.mock_resolved_value(Err(error));
                    }
                } else if once {
                    provider
                        .chat_stream_spy
                        .mock_resolved_value_once(Err(error));
                } else {
                    provider.chat_stream_spy.mock_resolved_value(Err(error));
                }
            }
            "toolFlow" => provider.simulate_tool_call_flow(
                calls_of(&step, "toolCalls"),
                &s(&step, "final"),
                given(&step, "intermediate")
                    .map(|v| text(&v).to_string_lossy())
                    .as_deref(),
            ),
            "recovery" => provider.simulate_error_recovery_flow(
                tool_call_of(&field(&step, "first")),
                tool_call_of(&field(&step, "second")),
                &s(&step, "final"),
            ),
            "multi" => provider.simulate_multi_tool_sequence(
                array(&step, "sequences")
                    .iter()
                    .map(|q| (calls_of(q, "toolCalls"), s(q, "responseText")))
                    .collect(),
                &s(&step, "final"),
            ),
            "clear" => provider.clear(),
            "queries" => queries(&log, &provider, &step),
            "dump" => {
                say(
                    &log,
                    [
                        "interactions".into(),
                        list(provider.interactions().iter().map(|i| {
                            let [system, messages, tools] =
                                args_value(&i.system_prompt, &i.messages, &i.tools);
                            let r = &i.response;
                            obj([
                                ("systemPrompt", system),
                                ("messages", messages),
                                ("tools", tools),
                                (
                                    "response",
                                    response_value(&r.text, &r.tool_calls, r.stop_reason, &r.usage),
                                ),
                            ])
                        })),
                    ],
                );
                say(
                    &log,
                    [
                        "chatCalls".into(),
                        list(
                            provider
                                .chat_spy
                                .calls()
                                .iter()
                                .map(|(a, b, c)| list(args_value(a, b, c))),
                        ),
                    ],
                );
                say(
                    &log,
                    [
                        "streamCalls".into(),
                        list(
                            provider
                                .chat_stream_spy
                                .calls()
                                .iter()
                                .map(|(a, b, c, _)| list(args_value(a, b, c))),
                        ),
                    ],
                );
            }
            other => panic!("unknown step {other}"),
        }
    }
    list(log.take())
}

// ---- channel ----

fn attachment_of(value: &Value) -> Attachment {
    Attachment {
        r#type: AttachmentType::parse(&s(value, "type")).unwrap(),
        name: s(value, "name"),
        url: None,
        data: None,
        mime_type: None,
        size: given(value, "size").map(|v| to_number(&v)),
    }
}

fn attachment_value(a: &Attachment) -> Value {
    present(vec![
        ("type", Some(a.r#type.as_str().into())),
        ("name", Some(a.name.as_str().into())),
        ("size", a.size.map(Value::from)),
    ])
}

fn request_of(value: &Value) -> ConfirmationRequest {
    ConfirmationRequest {
        chat_id: s(value, "chatId"),
        user_id: None,
        question: js(value, "question"),
        options: array(value, "options").iter().map(text).collect(),
        details: given(value, "details").map(|v| Value::from(text(&v))),
    }
}

fn request_value(r: &ConfirmationRequest) -> Value {
    present(vec![
        ("chatId", Some(r.chat_id.as_str().into())),
        ("question", Some(r.question.clone().into())),
        (
            "options",
            Some(list(r.options.iter().map(|o| o.clone().into()))),
        ),
        ("details", r.details.clone().map(Value::from)),
    ])
}

fn captured(m: &CapturedMessage) -> Value {
    let format = match m.format {
        MessageFormat::Plain => "plain",
        MessageFormat::Markdown => "markdown",
    };
    obj([
        ("chatId", m.chat_id.as_str().into()),
        ("text", m.text.clone().into()),
        ("format", format.into()),
    ])
}

/// The clock of the run stands where the recording pinned it.
fn pinned_id(id: &str) -> String {
    let mut parts = id.splitn(3, '-');
    let (head, now, rest) = (parts.next(), parts.next(), parts.next());
    match (head, now.and_then(|n| n.parse::<f64>().ok()), rest) {
        (Some("stream"), Some(now), Some(rest)) => {
            assert!((now - date_now()).abs() < 60_000.0, "{id}");
            format!("stream-{T0}-{rest}")
        }
        _ => id.to_owned(),
    }
}

fn two(a: &str, b: &JsString) -> Value {
    list([a.into(), b.clone().into()])
}

fn channel_calls(c: &MockChannelAdapter) -> Value {
    let update =
        |calls: Vec<(String, String, JsString)>| {
            list(calls.iter().map(|(a, id, t)| {
                list([a.as_str().into(), pinned_id(id).into(), t.clone().into()])
            }))
        };
    obj([
        (
            "sendText",
            list(c.send_text_spy.calls().iter().map(|(a, b)| two(a, b))),
        ),
        (
            "sendMarkdown",
            list(c.send_markdown_spy.calls().iter().map(|(a, b)| two(a, b))),
        ),
        (
            "typing",
            list(
                c.send_typing_indicator_spy
                    .calls()
                    .into_iter()
                    .map(|a| list([a.into()])),
            ),
        ),
        (
            "attachment",
            list(
                c.send_attachment_spy
                    .calls()
                    .iter()
                    .map(|(a, b)| list([a.as_str().into(), attachment_value(b)])),
            ),
        ),
        (
            "confirm",
            list(
                c.request_confirmation_spy
                    .calls()
                    .iter()
                    .map(|r| list([request_value(r)])),
            ),
        ),
        (
            "startStream",
            list(
                c.start_streaming_spy
                    .calls()
                    .into_iter()
                    .map(|a| list([a.into()])),
            ),
        ),
        ("updateStream", update(c.update_streaming_spy.calls())),
        ("finalizeStream", update(c.finalize_streaming_spy.calls())),
    ])
}

fn incoming_value(m: &IncomingMessage) -> Value {
    obj([
        ("channelType", m.channel_type.as_str().into()),
        ("chatId", m.chat_id.as_str().into()),
        ("userId", m.user_id.as_str().into()),
        ("text", m.text.clone().into()),
        (
            "attachments",
            m.attachments
                .as_ref()
                .map_or(Value::Null, |a| list(a.iter().map(attachment_value))),
        ),
        (
            "replyTo",
            m.reply_to.as_deref().map_or(Value::Null, Value::from),
        ),
        ("at", (m.timestamp > 0.0).into()),
    ])
}

fn sends(
    channel: &Rc<MockChannelAdapter>,
    step: &Value,
    markdown: bool,
) -> impl std::future::Future<Output = Result<Value, AppError>> + 'static {
    let (channel, chat, body) = (channel.clone(), s(step, "chatId"), js(step, "text"));
    async move {
        if markdown {
            channel.send_markdown(&chat, &body, None).await?;
        } else {
            channel.send_text(&chat, &body).await?;
        }
        Ok(Value::Null)
    }
}

async fn channel_script(input: Value) -> Value {
    let log: Log = Log::default();
    let config = field(&input, "config");
    let overrides = MockChannelOverrides {
        channel_type: given(&config, "channelType")
            .map(|v| ChannelType::from(text(&v).to_string_lossy().as_str())),
        name: given(&config, "name").map(|v| text(&v).to_string_lossy()),
        supports_streaming: flag(&config, "supportsStreaming"),
        supports_rich_messaging: flag(&config, "supportsRichMessaging"),
        supports_interactivity: flag(&config, "supportsInteractivity"),
        auto_confirm: flag(&config, "autoConfirm"),
    };
    let channel = match s(&input, "preset").as_str() {
        "telegram" => create_mock_telegram_channel(overrides),
        "discord" => create_mock_discord_channel(overrides),
        _ => Rc::new(MockChannelAdapter::new(MockChannelConfig {
            channel_type: overrides.channel_type.unwrap(),
            name: overrides.name.unwrap(),
            supports_streaming: overrides.supports_streaming,
            supports_rich_messaging: overrides.supports_rich_messaging,
            supports_interactivity: overrides.supports_interactivity,
            auto_confirm: overrides.auto_confirm,
        })),
    };
    let randoms: RefCell<std::collections::VecDeque<f64>> =
        RefCell::new(array(&input, "randoms").iter().map(to_number).collect());
    channel.set_random(move || randoms.borrow_mut().pop_front().unwrap_or(0.5));
    say(
        &log,
        [
            "new".into(),
            channel.name.as_str().into(),
            channel.channel_type.as_str().into(),
            list(
                [
                    channel.supports_streaming,
                    channel.supports_rich_messaging,
                    channel.supports_interactivity,
                    channel.auto_confirm,
                ]
                .map(Value::from),
            ),
        ],
    );
    let dynamic: &dyn Channel = channel.as_ref();
    say(
        &log,
        [
            "capabilities".into(),
            supports_streaming(Some(dynamic)).is_some().into(),
            supports_rich_messaging(Some(dynamic)).is_some().into(),
            supports_interactivity(Some(dynamic)).is_some().into(),
        ],
    );
    let streams: Rc<RefCell<Vec<Option<String>>>> = Rc::default();
    for step in array(&input, "steps") {
        let action = s(&step, "do");
        let absent = match action.as_str() {
            "typing" | "attachment" => channel.rich_messaging().is_none(),
            "confirm" => channel.interactive().is_none(),
            "startStream" | "updateStream" | "finalizeStream" => channel.streaming().is_none(),
            _ => false,
        };
        if absent {
            say(&log, [action.as_str().into(), "absent".into()]);
            continue;
        }
        let stream_id = |step: &Value| {
            let at = to_number(&field(step, "stream")) as usize;
            streams
                .borrow()
                .get(at)
                .cloned()
                .flatten()
                .unwrap_or_else(|| "no-such-stream".to_owned())
        };
        let chat = s(&step, "chatId");
        let body = js(&step, "text");
        match action.as_str() {
            "onMessage" => {
                let (log, thrown) = (log.clone(), given(&step, "throw"));
                let handler: MessageHandler = Rc::new(move |m| {
                    say(&log, ["handled".into(), incoming_value(&m)]);
                    let thrown = thrown.clone();
                    Box::pin(async move {
                        match thrown {
                            Some(message) => Err(AppError::new(text(&message).to_string_lossy())),
                            None => Ok(()),
                        }
                    })
                });
                sb_contracts::channels::channel_core_interface::IChannelReceiver::on_message(
                    channel.as_ref(),
                    handler,
                );
            }
            "incoming" => {
                let (channel, step) = (channel.clone(), step.clone());
                timed(&log, "incoming", async move {
                    channel
                        .simulate_incoming_message(
                            &s(&step, "chatId"),
                            &js(&step, "text"),
                            given(&step, "userId")
                                .map(|v| text(&v).to_string_lossy())
                                .as_deref(),
                            given(&step, "attachments").map(|_| {
                                array(&step, "attachments")
                                    .iter()
                                    .map(attachment_of)
                                    .collect()
                            }),
                            given(&step, "replyTo")
                                .map(|v| text(&v).to_string_lossy())
                                .as_deref(),
                        )
                        .await
                        .map(|()| Value::Null)
                })
                .await;
            }
            "connect" => {
                let channel = channel.clone();
                timed(&log, "connect", async move {
                    channel.connect().await.map(|()| Value::Null)
                })
                .await;
            }
            "disconnect" => {
                let channel = channel.clone();
                timed(&log, "disconnect", async move {
                    channel.disconnect().await.map(|()| Value::Null)
                })
                .await;
            }
            "healthy" => say(&log, ["healthy".into(), channel.is_healthy().into()]),
            "sendText" => timed(&log, "sendText", sends(&channel, &step, false)).await,
            "sendMarkdown" => timed(&log, "sendMarkdown", sends(&channel, &step, true)).await,
            "typing" => {
                let channel = channel.clone();
                timed(&log, "typing", async move {
                    channel
                        .send_typing_indicator(&chat)
                        .await
                        .map(|()| Value::Null)
                })
                .await;
            }
            "attachment" => {
                let (channel, a) = (channel.clone(), attachment_of(&field(&step, "attachment")));
                timed(&log, "attachment", async move {
                    channel
                        .send_attachment(&chat, a)
                        .await
                        .map(|()| Value::Null)
                })
                .await;
            }
            "confirm" => {
                let (channel, request) = (channel.clone(), request_of(&field(&step, "request")));
                timed(&log, "confirm", async move {
                    channel.request_confirmation(request).await.map(Value::from)
                })
                .await;
            }
            "startStream" => {
                let (channel, streams) = (channel.clone(), streams.clone());
                timed(&log, "startStream", async move {
                    // The recording wraps this call in a function of its own.
                    let id =
                        start(async move { channel.start_streaming_message(&chat).await }).await?;
                    streams.borrow_mut().push(id.clone());
                    Ok(id.map_or(Value::Null, |id| pinned_id(&id).into()))
                })
                .await;
            }
            "updateStream" => {
                let (channel, id) = (channel.clone(), stream_id(&step));
                timed(&log, "updateStream", async move {
                    channel
                        .update_streaming_message(&chat, &id, &body)
                        .await
                        .map(|()| Value::Null)
                })
                .await;
            }
            "finalizeStream" => {
                let (channel, id) = (channel.clone(), stream_id(&step));
                timed(&log, "finalizeStream", async move {
                    channel
                        .finalize_streaming_message(&chat, &id, &body)
                        .await
                        .map(|()| Value::Null)
                })
                .await;
            }
            "rejectSpy" => {
                let error = Err(AppError::new(s(&step, "message")));
                let once = flag(&step, "once") == Some(true);
                macro_rules! reject {
                    ($spy:ident) => {
                        if once {
                            channel.$spy.mock_resolved_value_once(error)
                        } else {
                            channel.$spy.mock_resolved_value(error)
                        }
                    };
                }
                match s(&step, "spy").as_str() {
                    "sendText" => reject!(send_text_spy),
                    "sendMarkdown" => reject!(send_markdown_spy),
                    "typing" => reject!(send_typing_indicator_spy),
                    "attachment" => reject!(send_attachment_spy),
                    "confirm" => reject!(request_confirmation_spy),
                    "startStream" => reject!(start_streaming_spy),
                    "updateStream" => reject!(update_streaming_spy),
                    "finalizeStream" => reject!(finalize_streaming_spy),
                    other => panic!("unknown spy {other}"),
                }
            }
            "together" => {
                let running: Vec<_> = array(&step, "calls")
                    .into_iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let call = sends(&channel, &c, s(&c, "do") == "sendMarkdown");
                        let log = log.clone();
                        start(async move {
                            let mut entry = vec!["settled".into(), (i as f64).into()];
                            if let Err(error) = start(call).await {
                                entry.push(failed(&error));
                            }
                            say(&log, entry);
                        })
                    })
                    .collect();
                for task in running {
                    task.await;
                }
            }
            "queries" => {
                say(
                    &log,
                    [
                        "messagesForChat".into(),
                        list(channel.get_messages_for_chat(&chat).iter().map(captured)),
                    ],
                );
                say(
                    &log,
                    [
                        "markdownsForChat".into(),
                        list(channel.get_markdowns_for_chat(&chat).iter().map(captured)),
                    ],
                );
                say(
                    &log,
                    [
                        "has".into(),
                        channel.has_message_containing(&body, None).into(),
                        channel.has_message_containing(&body, Some(&chat)).into(),
                        channel.has_markdown_containing(&body, None).into(),
                        channel.has_markdown_containing(&body, Some(&chat)).into(),
                        channel.has_message_containing(&body, Some("")).into(),
                    ],
                );
                let last = channel.get_last_markdown(&chat);
                say(
                    &log,
                    [
                        "lastMarkdown".into(),
                        last.as_ref().map_or(Value::Null, captured),
                    ],
                );
            }
            "assertConfirmation" => {
                let question = given(&step, "question").map(|v| text(&v));
                let chat = given(&step, "chatId").map(|v| text(&v).to_string_lossy());
                match channel.assert_confirmation_requested(question.as_ref(), chat.as_deref()) {
                    Ok(()) => say(&log, ["confirmed".into()]),
                    Err(error) => say(&log, ["confirmed".into(), failed(&error.into())]),
                }
            }
            "clear" => channel.clear(),
            "dump" => {
                say(
                    &log,
                    [
                        "sentMessages".into(),
                        list(channel.sent_messages().iter().map(captured)),
                    ],
                );
                say(
                    &log,
                    [
                        "sentMarkdowns".into(),
                        list(channel.sent_markdowns().iter().map(captured)),
                    ],
                );
                say(
                    &log,
                    [
                        "confirmations".into(),
                        list(channel.confirmations().iter().map(|c| {
                            present(vec![
                                ("chatId", Some(c.chat_id.as_str().into())),
                                ("question", Some(c.question.clone().into())),
                                (
                                    "options",
                                    Some(list(c.options.iter().map(|o| o.clone().into()))),
                                ),
                                ("details", c.details.clone().map(Value::from)),
                                ("response", Some(c.response.clone().into())),
                            ])
                        })),
                    ],
                );
                say(
                    &log,
                    [
                        "typingIndicators".into(),
                        list(channel.typing_indicators().into_iter().map(Value::from)),
                    ],
                );
                say(
                    &log,
                    [
                        "attachments".into(),
                        list(channel.attachments().iter().map(|(chat, a)| {
                            obj([
                                ("chatId", chat.as_str().into()),
                                ("attachment", attachment_value(a)),
                            ])
                        })),
                    ],
                );
                say(
                    &log,
                    [
                        "streams".into(),
                        list(channel.streams().iter().map(|(id, st)| {
                            list([
                                pinned_id(id).into(),
                                st.chat_id.as_str().into(),
                                list(st.chunks.iter().map(|c| c.clone().into())),
                                st.finalized.into(),
                            ])
                        })),
                    ],
                );
                say(&log, ["calls".into(), channel_calls(&channel)]);
            }
            other => panic!("unknown step {other}"),
        }
    }
    list(log.take())
}

// ---- test-helpers ----

fn execution_value(r: &ToolExecutionResult) -> Value {
    present(vec![
        ("content", Some(r.content.clone().into())),
        ("isError", r.is_error.map(Value::from)),
    ])
}

fn context_value() -> Value {
    let c = create_tool_context();
    obj([
        ("projectPath", c.project_path.into()),
        ("workingDirectory", c.working_directory.into()),
        ("readOnly", c.read_only.into()),
    ])
}

async fn vault_steps(log: &Log) {
    let vault = Rc::new(create_fake_vault());
    say(
        log,
        [
            "vault".into(),
            vault.id().into(),
            vault.kind().as_str().into(),
            vault.root_path().into(),
        ],
    );
    vault.init().await.unwrap();
    say(log, ["init".into(), Value::Null]);
    let sync = vault.sync().await.unwrap();
    say(
        log,
        [
            "sync".into(),
            obj([
                ("changed", sync.changed.into()),
                ("failed", sync.failed.into()),
                ("durationMs", sync.duration_ms.into()),
            ]),
        ],
    );
    let query = vault
        .query(VaultQuery {
            text: "q".into(),
            ..VaultQuery::default()
        })
        .await
        .unwrap();
    assert!(query.hits.is_empty());
    say(
        log,
        [
            "query".into(),
            obj([
                ("hits", list([])),
                ("budgetUsed", query.budget_used.into()),
                ("truncated", query.truncated.into()),
            ]),
        ],
    );
    let stats = vault.stats().await.unwrap();
    say(
        log,
        [
            "stats".into(),
            obj([
                ("fileCount", stats.file_count.into()),
                ("symbolCount", stats.symbol_count.into()),
                ("chunkCount", stats.chunk_count.into()),
                ("lastIndexedAt", stats.last_indexed_at.unwrap().into()),
                ("dbBytes", stats.db_bytes.into()),
            ]),
        ],
    );
    vault.dispose().await.unwrap();
    say(log, ["dispose".into(), Value::Null]);
    assert!(vault.list_files().unwrap().is_empty());
    say(log, ["listFiles".into(), list([])]);
    say(
        log,
        [
            "readFile".into(),
            vault.read_file("a.cs").await.unwrap().into(),
        ],
    );
    vault.on_update(Rc::new(|_| ())).unwrap()();
    say(log, ["onUpdate".into(), Value::Null]);
}

async fn helpers_script(input: Value) -> Value {
    let log: Log = Log::default();
    let store = create_fake_vector_store(flag(&input, "semantic"));
    let embedding = create_fake_embedding();
    for step in array(&input, "steps") {
        match s(&step, "do").as_str() {
            "add" => {
                let id = store.add(vec![1.0], field(&step, "payload")).unwrap();
                say(&log, ["add".into(), id.into()]);
            }
            "remove" => store.remove(to_number(&field(&step, "id"))).unwrap(),
            "search" => {
                let hits = store
                    .search(vec![1.0], to_number(&field(&step, "k")))
                    .unwrap();
                say(
                    &log,
                    [
                        "search".into(),
                        list(hits.into_iter().map(|h| {
                            obj([
                                ("id", h.id.into()),
                                ("score", h.score.into()),
                                ("payload", h.payload.unwrap()),
                            ])
                        })),
                    ],
                );
            }
            "clear" => store.clear().unwrap(),
            "semantic" => say(&log, ["semantic".into(), store.semantic().unwrap().into()]),
            "embed" => {
                let texts = array(&step, "texts").iter().map(text).collect();
                let vectors = embedding.embed(texts).await.unwrap();
                say(
                    &log,
                    [
                        "embed".into(),
                        embedding.model().into(),
                        embedding.dim().into(),
                        list(
                            vectors
                                .iter()
                                .map(|v| list(v.iter().map(|x| f64::from(*x).into()))),
                        ),
                    ],
                );
            }
            "vault" => vault_steps(&log).await,
            "identity" => {
                let i = make_identity_state();
                assert_eq!(i.previous_session_activity_ts, None);
                say(
                    &log,
                    [
                        "identity".into(),
                        obj([
                            ("agentUuid", i.agent_uuid.into()),
                            ("agentName", i.agent_name.into()),
                            ("firstBootTs", i.first_boot_ts.into()),
                            ("bootCount", i.boot_count.into()),
                            ("cumulativeUptimeMs", i.cumulative_uptime_ms.into()),
                            ("lastActivityTs", i.last_activity_ts.into()),
                            ("totalMessages", i.total_messages.into()),
                            ("totalTasks", i.total_tasks.into()),
                            ("projectContext", i.project_context.into()),
                            ("cleanShutdown", i.clean_shutdown.into()),
                        ]),
                    ],
                );
            }
            "goalTree" => {
                let tree = make_goal_tree(&s(&step, "task"));
                let ago = |t: f64| {
                    // The recording's clock stands still; this one has run a little.
                    let ago = date_now() - t;
                    Value::from((ago / 1000.0).floor() * 1000.0)
                };
                let nodes = list(tree.nodes.iter().map(|(id, n)| {
                    assert_eq!(n.parent_id, None);
                    let at = |t: f64| {
                        let back = date_now() - t;
                        Value::from(T0 - (back / 1000.0).floor() * 1000.0)
                    };
                    list([
                        id.as_str().into(),
                        obj([
                            ("id", n.id.as_str().into()),
                            ("parentId", Value::Null),
                            ("task", n.task.clone().into()),
                            ("dependsOn", list([])),
                            ("depth", n.depth.into()),
                            ("status", n.status.as_str().into()),
                            ("createdAt", at(n.created_at)),
                            ("updatedAt", at(n.updated_at)),
                        ]),
                    ])
                }));
                say(
                    &log,
                    [
                        "goalTree".into(),
                        obj([
                            ("rootId", tree.root_id.into()),
                            ("sessionId", tree.session_id.into()),
                            ("taskDescription", tree.task_description.into()),
                            ("nodes", nodes),
                            ("createdAt", ago(tree.created_at)),
                        ]),
                    ],
                );
            }
            "tool" => {
                let result = field(&step, "result");
                let tool = Rc::new(create_mock_tool(
                    &s(&step, "name"),
                    ToolResultOverrides {
                        content: given(&result, "content").map(|v| text(&v)),
                        is_error: flag(&result, "isError"),
                        metadata: None,
                    },
                ));
                say(
                    &log,
                    [
                        "tool".into(),
                        tool.name().into(),
                        tool.description().into(),
                        Value::Object(tool.input_schema()),
                    ],
                );
                timed(&log, "execute", async move {
                    tool.execute(Object::new(), create_tool_context())
                        .await
                        .map(|r| execution_value(&r))
                })
                .await;
            }
            "context" => say(&log, ["context".into(), context_value()]),
            "provider" => {
                let r = field(&step, "response");
                let provider = Rc::new(sb_testkit::test_helpers::create_mock_provider(
                    ResponseOverrides {
                        text: given(&r, "text").map(|v| text(&v)),
                        tool_calls: given(&r, "toolCalls").map(|_| calls_of(&r, "toolCalls")),
                        stop_reason: given(&r, "stopReason")
                            .map(|v| StopReason::parse(&text(&v).to_string_lossy()).unwrap()),
                        usage: None,
                    },
                ));
                let c = provider.capabilities();
                assert!(provider.clone().as_streaming().is_none());
                say(
                    &log,
                    [
                        "provider".into(),
                        provider.name().into(),
                        obj([
                            ("maxTokens", c.max_tokens.into()),
                            ("streaming", c.streaming.into()),
                            ("structuredStreaming", c.structured_streaming.into()),
                            ("toolCalling", c.tool_calling.into()),
                            ("vision", c.vision.into()),
                            ("systemPrompt", c.system_prompt.into()),
                        ]),
                    ],
                );
                timed(&log, "chat", async move {
                    provider
                        .chat(&"s".into(), Vec::new(), Vec::new(), None)
                        .await
                        .map(|r| reply_value(&r))
                })
                .await;
            }
            "channel" => {
                let channel = Rc::new(create_mock_channel());
                say(
                    &log,
                    [
                        "channel".into(),
                        channel.name().into(),
                        IChannelCore::is_healthy(channel.as_ref()).into(),
                    ],
                );
                let c = channel.clone();
                timed(&log, "connect", async move {
                    IChannelCore::connect(c.as_ref())
                        .await
                        .map(|()| Value::Null)
                })
                .await;
                let c = channel.clone();
                timed(&log, "sendText", async move {
                    IChannelSender::send_text(c.as_ref(), "a", &"b".into())
                        .await
                        .map(|()| Value::Null)
                })
                .await;
                let c = channel.clone();
                timed(&log, "sendMarkdown", async move {
                    IChannelSender::send_markdown(c.as_ref(), "a", &"b".into(), None)
                        .await
                        .map(|()| Value::Null)
                })
                .await;
                let c = channel.clone();
                timed(&log, "disconnect", async move {
                    IChannelCore::disconnect(c.as_ref())
                        .await
                        .map(|()| Value::Null)
                })
                .await;
            }
            other => panic!("unknown step {other}"),
        }
    }
    list(log.take())
}

// ---- probe ----

fn reply_of(value: &Value) -> probe_endpoint::FakeReply {
    probe_endpoint::FakeReply {
        status: given(value, "status").map(|v| to_number(&v)),
        error: given(value, "error").map(|v| text(&v)),
        text: given(value, "text").map(|v| text(&v)),
        tool_arguments: value.get("toolArguments").cloned(),
        finish: given(value, "finish").map(|v| text(&v)),
    }
}

async fn probe_script(input: Value) -> Value {
    let log: Log = Log::default();
    let replies = field(&input, "replies");
    let heard = log.clone();
    let endpoint = probe_endpoint::fake_probe_endpoint(Some(Rc::new(move |step, _| {
        say(&heard, ["step".into(), step.as_str().into()]);
        replies.get(step.as_str()).map(reply_of)
    })));
    for request in array(&input, "requests") {
        let body = match &request {
            Value::Null => None,
            Value::String(raw) => Some(FetchBody::Text(raw.to_string_lossy())),
            other => Some(FetchBody::Text(sb_js::json::stringify(other).unwrap())),
        };
        let init = RequestInit {
            method: Some("POST".to_owned()),
            headers: Vec::new(),
            body,
            signal: None,
            manual_redirect: false,
        };
        match endpoint
            .fetch("https://endpoint.invalid/v1/chat/completions", init)
            .await
        {
            Ok(response) => {
                let body = response.text().await.unwrap();
                say(
                    &log,
                    [
                        "response".into(),
                        response.status.into(),
                        response.headers.get("content-type").unwrap().into(),
                        body.into(),
                    ],
                );
            }
            Err(error) => {
                let name = error.name().to_owned();
                say(
                    &log,
                    [
                        "threw".into(),
                        name.into(),
                        obj([("error", error.message_js().into())]),
                    ],
                );
            }
        }
    }
    say(&log, ["bodies".into(), list(endpoint.bodies())]);
    list(log.take())
}

// ---- mock http ----

fn bytes_value(bytes: &[u8]) -> Value {
    list(bytes.iter().map(|b| f64::from(*b).into()))
}

async fn http_script(input: Value) -> Value {
    let log: Log = Log::default();
    let res = create_mock_res();
    for step in array(&input, "steps") {
        match s(&step, "do").as_str() {
            "writeHead" => res.write_head(
                to_number(&field(&step, "status")) as u16,
                step.get("headers").and_then(Value::as_object).cloned(),
            ),
            "end" => res.end(given(&step, "data").map(|v| text(&v)).as_ref()),
            "state" => say(
                &log,
                [
                    "res".into(),
                    f64::from(res.status_code()).into(),
                    Value::Object(res.headers()),
                    res.body().into(),
                    list(res.write_head.calls().into_iter().map(|(status, headers)| {
                        list([
                            f64::from(status).into(),
                            headers.map_or(Value::Null, Value::Object),
                        ])
                    })),
                    list(
                        res.end
                            .calls()
                            .into_iter()
                            .map(|data| list([data.map_or(Value::Null, Value::from)])),
                    ),
                ],
            ),
            "json" => match response_json(&res) {
                Ok(value) => say(&log, ["json".into(), value]),
                Err(_) => say(&log, ["json".into(), "SyntaxError".into()]),
            },
            "split" => {
                let characters: Vec<String> = array(&step, "characters")
                    .iter()
                    .map(|c| text(c).to_string_lossy())
                    .collect();
                let characters: Vec<&str> = characters.iter().map(String::as_str).collect();
                match split_inside_characters(&s(&step, "text"), &characters) {
                    Ok(chunks) => say(
                        &log,
                        ["split".into(), list(chunks.iter().map(|c| bytes_value(c)))],
                    ),
                    Err(error) => say(&log, ["split".into(), failed(&error.into())]),
                }
            }
            "req" => {
                let req = if s(&step, "kind") == "mock" {
                    create_mock_req(given(&step, "body").map(|_| s(&step, "body")).as_deref())
                } else {
                    create_chunked_req(
                        array(&step, "chunks")
                            .iter()
                            .map(|c| {
                                c.as_array()
                                    .unwrap()
                                    .iter()
                                    .map(|b| to_number(b) as u8)
                                    .collect()
                            })
                            .collect(),
                    )
                };
                say(
                    &log,
                    [
                        "destroy".into(),
                        if req.destroy.is_some() {
                            "function".into()
                        } else {
                            "undefined".into()
                        },
                    ],
                );
                let silent = s(&step, "kind") == "mock" && given(&step, "body").is_none();
                let ended = sb_rt::Task::<()>::pending();
                if !silent {
                    let ended = ended.clone();
                    req.events.on("end", move |_| {
                        ended.settle(());
                        Ok(())
                    });
                }
                let heard = log.clone();
                req.events.on("data", move |event| {
                    if let ReqEvent::Data(chunk) = event {
                        say(&heard, ["data".into(), bytes_value(chunk)]);
                    }
                    Ok(())
                });
                let heard = log.clone();
                req.events.on("end", move |_| {
                    say(&heard, ["end".into()]);
                    Ok(())
                });
                say(&log, ["listening".into()]);
                if silent {
                    set_immediate().await;
                } else {
                    ended.await;
                }
            }
            "stream" => {
                let address = given(&step, "address").map(|_| s(&step, "address"));
                let req = create_stream_req(&s(&step, "body"), address.as_deref());
                say(
                    &log,
                    [
                        "socket".into(),
                        req.remote_address.clone().unwrap().into(),
                        Value::Object(req.headers.borrow().clone()),
                    ],
                );
                while let Some(chunk) = req.next_chunk().await.unwrap() {
                    say(&log, ["chunk".into(), bytes_value(&chunk)]);
                }
            }
            "wait" => {
                let late = given(&step, "after").map(|after| {
                    let (res, after) = (res.clone(), to_number(&after) as u32);
                    start(async move {
                        for _ in 0..after {
                            set_immediate().await;
                        }
                        res.end(Some(&"late".into()));
                    })
                });
                wait_for_response(&res).await;
                say(
                    &log,
                    ["waited".into(), (res.end.call_count() as f64).into()],
                );
                if let Some(late) = late {
                    late.await;
                }
            }
            other => panic!("unknown step {other}"),
        }
    }
    list(log.take())
}

// ---- the rest ----

fn pure(input: &Value) -> Value {
    match s(input, "fn").as_str() {
        "nunit" => parse_test_run(&s(input, "xml"))
            .unwrap()
            .map_or(Value::Null, |o| {
                obj([
                    ("result", o.result.into()),
                    ("total", o.total.into()),
                    ("passed", o.passed.into()),
                    ("failed", o.failed.into()),
                ])
            }),
        "fakeKey" => fake_key::fake_key(&s(input, "prefix"), &s(input, "body")).into(),
        "missingLocalFixture" => {
            local_fixtures::missing_local_fixture(&s(input, "name"), &s(input, "what")).into()
        }
        "isAtOrUnder" => {
            permission_faults::is_at_or_under(&s(input, "candidate"), &s(input, "root")).into()
        }
        "permissionDenied" => {
            let e = permission_faults::permission_denied(&s(input, "syscall"), &s(input, "target"));
            obj([
                ("message", e.to_string().into()),
                ("code", permission_faults::PermissionDenied::CODE.into()),
                (
                    "errno",
                    f64::from(permission_faults::PermissionDenied::ERRNO).into(),
                ),
                ("syscall", e.syscall.into()),
                ("path", e.path.into()),
            ])
        }
        "probeConstants" => list([
            probe_endpoint::PROBE_CSHARP.into(),
            probe_endpoint::PROBE_SUMMARY.into(),
            probe_endpoint::probe_arguments(),
        ]),
        other => panic!("unknown fn {other}"),
    }
}

// ---- the usage-ledger harness ----

fn booked_value(row: &BookedCost) -> Value {
    let m = &row.metadata;
    let text = |v: &Option<String>| v.as_deref().map(Value::from);
    obj([
        ("amount", row.amount.into()),
        ("source", row.source.as_str().into()),
        (
            "metadata",
            present(vec![
                ("model", text(&m.model)),
                ("tokensIn", m.tokens_in.map(Value::from)),
                ("tokensOut", m.tokens_out.map(Value::from)),
                ("triggerName", text(&m.trigger_name)),
                ("agentId", text(&m.agent_id)),
                ("reservationId", text(&m.reservation_id)),
                ("taskId", text(&m.task_id)),
                ("campaignId", text(&m.campaign_id)),
            ]),
        ),
    ])
}

fn event_value(e: &TaskUsageEvent) -> Value {
    present(vec![
        ("provider", Some(e.provider.as_str().into())),
        ("model", e.model.as_deref().map(Value::from)),
        ("inputTokens", Some(e.input_tokens.into())),
        ("outputTokens", Some(e.output_tokens.into())),
        (
            "cacheCreationInputTokens",
            e.cache_creation_input_tokens.map(Value::from),
        ),
        (
            "cacheReadInputTokens",
            e.cache_read_input_tokens.map(Value::from),
        ),
    ])
}

fn scripted_of(p: &Value) -> Rc<ScriptedProvider> {
    let replies = array(p, "replies")
        .iter()
        .map(|r| match given(r, "throw") {
            Some(message) => ScriptedReply::Error(AppError::new(message_text(&message))),
            None => ScriptedReply::Reply {
                text: js(r, "text"),
                usage: given(r, "usage").map(|u| {
                    let pair = u.as_array().unwrap_or_default();
                    usage(to_number(&pair[0]), to_number(&pair[1]))
                }),
            },
        })
        .collect();
    let streaming = flag(p, "streaming").unwrap_or(false);
    Rc::new(scripted_provider(&s(p, "name"), replies, streaming))
}

fn message_text(value: &Value) -> String {
    text(value).to_string_lossy()
}

async fn ledger_script(input: Value) -> Value {
    // `billed_call` warns through the process logger, which only has to exist here.
    let file = std::env::temp_dir().join(format!("sb-testkit-replay-{}.log", std::process::id()));
    sb_log::logger::create_logger("error", &file.to_string_lossy()).unwrap();
    let log: Log = Rc::default();
    let harness = install_usage_ledger_harness().unwrap();
    let sink = harness.run_sink();
    let providers: Vec<_> = array(&input, "providers").iter().map(scripted_of).collect();
    for (i, p) in providers.iter().enumerate() {
        let c = &p.capabilities;
        say(
            &log,
            [
                "provider".into(),
                (i as f64).into(),
                p.name.as_str().into(),
                obj([
                    ("maxTokens", c.max_tokens.into()),
                    ("streaming", c.streaming.into()),
                    ("structuredStreaming", c.structured_streaming.into()),
                    ("toolCalling", c.tool_calling.into()),
                    ("vision", c.vision.into()),
                    ("systemPrompt", c.system_prompt.into()),
                ]),
                if p.chat_stream.is_some() {
                    "function".into()
                } else {
                    "undefined".into()
                },
            ],
        );
    }
    for step in array(&input, "steps") {
        let at = given(&step, "provider").map_or(0, |v| to_number(&v) as usize);
        let provider = providers[at].clone();
        let billing = || match given(&step, "ownerless") {
            Some(source) => ProviderCallBilling::Ownerless(OwnerlessBilling {
                purpose: s(&step, "purpose"),
                ownerless: match message_text(&source).as_str() {
                    "chat" => BudgetSource::Chat,
                    "daemon" => BudgetSource::Daemon,
                    "agent" => BudgetSource::Agent,
                    other => panic!("unknown source {other}"),
                },
                campaign_id: None,
                served: None,
            }),
            None => ProviderCallBilling::Run(RunBilling {
                purpose: s(&step, "purpose"),
                on_usage: Some(sink.on_usage.clone()),
                served: None,
            }),
        };
        let messages = vec![ConversationMessage::User(UserMessage {
            content: UserContent::Text("m".into()),
        })];
        let system = JsString::from("sys");
        match s(&step, "do").as_str() {
            "chat" => {
                let call = billed_chat(provider, billing(), system, messages, Vec::new(), None);
                timed_call(
                    &log,
                    "chat",
                    async move { call.await.map(|r| reply_value(&r)) },
                )
                .await;
            }
            "text" => {
                let call =
                    billed_stream_or_chat_text(provider, billing(), system, "m".into(), None, None);
                timed_call(
                    &log,
                    "text",
                    async move { call.await.map(|r| reply_value(&r)) },
                )
                .await;
            }
            "direct" => {
                timed(&log, "direct", async move {
                    provider
                        .chat(&system, messages, Vec::new(), None)
                        .await
                        .map(|r| reply_value(&r))
                })
                .await;
            }
            "directStream" => {
                let on_chunk = chunk_log(&log, None);
                timed(&log, "directStream", async move {
                    provider
                        .chat_stream(&system, messages, Vec::new(), on_chunk, None)
                        .await
                        .map(|r| reply_value(&r))
                })
                .await;
            }
            "expect" => {
                let expected = field(&step, "expected");
                let calls: Vec<_> = array(&expected, "calls")
                    .iter()
                    .map(|c| BilledCall {
                        input_tokens: to_number(&field(c, "inputTokens")),
                        output_tokens: to_number(&field(c, "outputTokens")),
                    })
                    .collect();
                let holds = std::panic::catch_unwind(AssertUnwindSafe(|| {
                    expect_billed_as_campaign_work(
                        &harness,
                        &s(&expected, "purpose"),
                        &s(&expected, "provider"),
                        &calls,
                    );
                }));
                say(
                    &log,
                    [
                        "expect".into(),
                        if holds.is_ok() { "holds" } else { "fails" }.into(),
                    ],
                );
            }
            "uninstall" => harness.uninstall(),
            other => panic!("unknown step {other}"),
        }
    }
    say(
        &log,
        [
            "booked".into(),
            list(harness.booked().iter().map(booked_value)),
        ],
    );
    say(
        &log,
        [
            "events".into(),
            list(sink.events.borrow().iter().map(event_value)),
        ],
    );
    let counted = harness.counted();
    say(
        &log,
        [
            "counted".into(),
            obj([
                ("input", counted.input.into()),
                ("output", counted.output.into()),
                ("dailyTokens", counted.daily_tokens.into()),
            ]),
        ],
    );
    let calls = providers.iter().map(|p| {
        list(p.calls().iter().map(|c| {
            obj([
                ("system", c.system.clone().into()),
                ("messages", list(c.messages.iter().map(message_value))),
            ])
        }))
    });
    say(&log, ["calls".into(), list(calls)]);
    let spies = providers.iter().map(|p| {
        list([
            (p.chat.calls().len() as f64).into(),
            p.chat_stream
                .as_ref()
                .map_or(Value::Null, |c| (c.calls().len() as f64).into()),
        ])
    });
    say(&log, ["spies".into(), list(spies)]);
    say(&log, ["warning".into(), UNMEASURED_WARNING.into()]);
    harness.uninstall();
    let entries = log.borrow().clone();
    Value::Array(entries)
}

fn run_case(case: &Case) -> Outcome {
    let input = case.input.clone();
    let op = case.op.clone();
    let value = sb_rt::run(async move {
        match op.as_str() {
            "provider" => provider_script(input).await,
            "channel" => channel_script(input).await,
            "helpers" => helpers_script(input).await,
            "probe" => probe_script(input).await,
            "http" => http_script(input).await,
            "ledger" => ledger_script(input).await,
            _ => pure(&input),
        }
    })
    .unwrap();
    // Through text, as the recording went: a `-0` or a NaN reads as it was written.
    Outcome::Ok(parse_js(&sb_js::json::stringify(&value).unwrap().into()).unwrap())
}

/// Whether the recorded answer holds only where `/` is `path.sep`: `isAtOrUnder` found a path
/// below its root. Such a case is left out on Windows.
fn under_by_slash(case: &Case) -> bool {
    let given = |key| case.input.get(key).and_then(Value::as_str);
    given("fn").is_some_and(|f| f.to_string_lossy() == "isAtOrUnder")
        && given("candidate") != given("root")
        && matches!(&case.expect, Outcome::Ok(Value::Bool(true)))
}

#[test]
fn replays_the_recorded_cases() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-testkit/W8-KIT1");
    for name in ["cases.json", "heldout.json"] {
        let path = fixtures.join(name);
        if name == "cases.json" || sb_replay::exists(&path) {
            if std::env::var_os("SB_DIFFS").is_some() {
                for case in sb_replay::load(&path).unwrap() {
                    let report = sb_replay::replay(std::slice::from_ref(&case), run_case);
                    if report.failed > 0 {
                        eprintln!(
                            "{}: {}",
                            case.name,
                            report
                                .first
                                .unwrap()
                                .chars()
                                .rev()
                                .take(300)
                                .collect::<String>()
                                .chars()
                                .rev()
                                .collect::<String>()
                        );
                    }
                }
            }
            let mut cases = load_here(&path).unwrap();
            cases.retain(|case| !(cfg!(windows) && under_by_slash(case)));
            assert!(!cases.is_empty(), "{}: no cases", path.display());
            let report = sb_replay::replay(&cases, run_case);
            assert!(report.failed == 0, "{}: {report}", path.display());
            eprintln!("{name}: {report}");
        }
    }
}
