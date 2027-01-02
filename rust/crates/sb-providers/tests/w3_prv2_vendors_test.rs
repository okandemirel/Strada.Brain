//! The vendor clients' tests of `src/agents/providers/`, ported. The original calls protected
//! methods (`parseResponse`, `buildMessages`, `buildRequestBody`, `buildHeaders`, the stream
//! hooks); here each is read through `chat` or `chatStream` against a server on this machine.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use common::wire::*;
use sb_config::config::config_types::defaults::{
    DEFAULT_LLM_PROVIDER_FIRST_RESPONSE_TIMEOUT_MS, DEFAULT_LLM_STREAM_INITIAL_TIMEOUT_MS,
};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, IStreamingProvider};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_log::logger::Level;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::http::Http;
use sb_providers::agents::providers::ollama::OllamaProvider;
use sb_providers::agents::providers::openai::{OpenAiProvider, ProviderDeps};
use sb_providers::agents::providers::openai_compat::prompt_cache_usage;
use sb_providers::agents::providers::{
    deepseek, fireworks, gemini, groq, kimi, minimax, mistral, opencode, openrouter, qwen, together,
};
use sb_rt::{Task, sleep, start};

// ─── the vendors, with the values of `PROVIDER_PRESETS` ──────────────────────

type Make = fn(&str, &str, &str, ProviderDeps) -> Result<OpenAiProvider, AppError>;

#[derive(Clone, Copy)]
struct Vendor {
    make: Make,
    model: &'static str,
}

const DEEPSEEK: Vendor = Vendor {
    make: deepseek::new,
    model: "deepseek-chat",
};
const REASONER: Vendor = Vendor {
    make: deepseek::new,
    model: "deepseek-reasoner",
};
const FIREWORKS: Vendor = Vendor {
    make: fireworks::new,
    model: "accounts/fireworks/models/llama4-maverick-instruct-basic",
};
const GEMINI: Vendor = Vendor {
    make: gemini::new,
    model: "gemini-3-flash-preview",
};
const GROQ: Vendor = Vendor {
    make: groq::new,
    model: "openai/gpt-oss-120b",
};
const KIMI: Vendor = Vendor {
    make: kimi::new,
    model: "kimi-for-coding",
};
const MINIMAX: Vendor = Vendor {
    make: minimax::new,
    model: "MiniMax-M2.7",
};
const MISTRAL: Vendor = Vendor {
    make: mistral::new,
    model: "mistral-large-latest",
};
const OPENCODE: Vendor = Vendor {
    make: opencode_new,
    model: "qwen3.6-plus",
};
const OPENROUTER: Vendor = Vendor {
    make: openrouter::new,
    model: "openai/gpt-5.2",
};
const QWEN: Vendor = Vendor {
    make: qwen::new,
    model: "qwen-max",
};
const TOGETHER: Vendor = Vendor {
    make: together::new,
    model: "meta-llama/Llama-4-Maverick-17B-128E-Instruct-FP8",
};
const OPENROUTER_URL: &str = "https://openrouter.ai/api/v1";

fn opencode_new(
    key: &str,
    model: &str,
    base: &str,
    deps: ProviderDeps,
) -> Result<OpenAiProvider, AppError> {
    opencode::new(key, model, base, "OpenCode (Zen/Go)", deps)
}

impl Vendor {
    fn with_model(self, model: &'static str) -> Self {
        Self { model, ..self }
    }

    fn on(self, server: &Server) -> OpenAiProvider {
        (self.make)("test-key", self.model, &server.origin(), server.deps()).unwrap()
    }

    /// For the tests that only read the name and the capabilities.
    fn idle(self) -> (String, ProviderCapabilities) {
        let server = Server::new(Vec::new());
        let provider = self.on(&server);
        (provider.name(), provider.capabilities())
    }
}

// ─── messages and replies ────────────────────────────────────────────────────

fn user(text: &str) -> ConversationMessage {
    ConversationMessage::User(UserMessage {
        content: UserContent::Text(text.into()),
    })
}

fn results(pairs: &[(&str, &str)]) -> ConversationMessage {
    ConversationMessage::User(UserMessage {
        content: UserContent::Blocks(
            pairs
                .iter()
                .map(|(id, content)| MessageContent::ToolResult {
                    tool_use_id: (*id).into(),
                    content: (*content).into(),
                    is_error: None,
                })
                .collect(),
        ),
    })
}

fn assistant(content: &str) -> ConversationMessage {
    calling(content, Vec::new())
}

fn calling(content: &str, calls: Vec<ToolCall>) -> ConversationMessage {
    ConversationMessage::Assistant(AssistantMessage {
        content: content.into(),
        tool_calls: (!calls.is_empty()).then_some(calls),
        stop_reason: None,
    })
}

fn object(text: &str) -> json::Object {
    parsed(text).as_object().unwrap().clone()
}

fn parsed(text: &str) -> Value {
    json::parse(text).unwrap()
}

fn call(id: &str, name: &str, input: &str, metadata: Option<&str>) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: name.to_owned().into(),
        input: object(input).into(),
        provider_metadata: metadata.map(object),
    }
}

/// A chat completion of one choice.
fn completion(message: &str, finish: &str, usage: &str) -> String {
    format!(r#"{{"choices":[{{"message":{message},"finish_reason":"{finish}"}}],"usage":{usage}}}"#)
}

const USAGE: &str = r#"{"prompt_tokens":10,"completion_tokens":5}"#;

fn ok_reply() -> Reply {
    json_reply(200, &completion(r#"{"content":"ok"}"#, "stop", USAGE))
}

/// `provider.parseResponse(data)`: the reply of one `chat`.
async fn parse(vendor: Vendor, data: &str) -> ProviderResponse {
    let server = Server::new(vec![json_reply(200, data)]);
    vendor
        .on(&server)
        .chat(&"sys".into(), vec![user("hi")], Vec::new(), None)
        .await
        .unwrap()
}

/// The request body of one `chat`: what `buildMessages` and `buildRequestBody` made.
async fn body(
    vendor: Vendor,
    system: &str,
    messages: Vec<ConversationMessage>,
    tools: Vec<ToolDefinition>,
) -> Value {
    let server = Server::new(vec![ok_reply()]);
    vendor
        .on(&server)
        .chat(&system.into(), messages, tools, None)
        .await
        .unwrap();
    server.bodies().remove(0)
}

fn array(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::Array(items)) => items.clone(),
        other => panic!("not an array: {other:?}"),
    }
}

async fn wire(vendor: Vendor, system: &str, messages: Vec<ConversationMessage>) -> Vec<Value> {
    array(
        body(vendor, system, messages, Vec::new())
            .await
            .get("messages"),
    )
}

fn string(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

fn role(message: &Value) -> String {
    string(message, "role").unwrap()
}

fn by_role<'a>(messages: &'a [Value], wanted: &str) -> &'a Value {
    messages.iter().find(|m| role(m) == wanted).unwrap()
}

fn text(response: &ProviderResponse) -> String {
    response.text.to_string_lossy()
}

fn used(response: &ProviderResponse) -> &TokenUsage {
    response.usage.as_ref().unwrap()
}

/// `toMatchObject({ cacheReadInputTokens, cacheReadField })`, `None` for neither.
fn assert_cache(usage: &TokenUsage, expected: Option<(f64, &str)>) {
    assert_eq!(usage.cache_read_input_tokens, expected.map(|e| e.0));
    assert_eq!(usage.cache_read_field.as_deref(), expected.map(|e| e.1));
}

const OPENAI_FIELD: &str = "prompt_tokens_details.cached_tokens";
const DEEPSEEK_FIELD: &str = "prompt_cache_hit_tokens";

async fn cache_shares(vendor: Vendor) {
    for (usage, expected) in [
        (
            r#"{"prompt_tokens":10,"completion_tokens":1,"prompt_tokens_details":{"cached_tokens":6}}"#,
            Some((6.0, OPENAI_FIELD)),
        ),
        (
            r#"{"prompt_tokens":10,"completion_tokens":1,"prompt_cache_hit_tokens":0}"#,
            Some((0.0, DEEPSEEK_FIELD)),
        ),
        (r#"{"prompt_tokens":10,"completion_tokens":1}"#, None),
    ] {
        let result = parse(vendor, &completion(r#"{"content":"x"}"#, "stop", usage)).await;
        assert_cache(used(&result), expected);
    }
}

/// One tool call, a null content and `finish_reason: "tool_calls"`.
async fn one_tool_call(vendor: Vendor, name: &str, arguments: &str) {
    let message = format!(
        r#"{{"content":null,"tool_calls":[{{"id":"call_1","type":"function","function":{{"name":"{name}","arguments":{arguments}}}}}]}}"#
    );
    let result = parse(vendor, &completion(&message, "tool_calls", USAGE)).await;
    assert_eq!(result.tool_calls.len(), 1);
    assert_eq!(result.tool_calls[0].name, name);
    assert_eq!(result.stop_reason, StopReason::ToolUse);
}

async fn total(vendor: Vendor, content: &str, usage: &str, expected: f64) {
    let message = format!(r#"{{"content":"{content}"}}"#);
    let result = parse(vendor, &completion(&message, "stop", usage)).await;
    assert_eq!(text(&result), content);
    assert_eq!(used(&result).total_tokens, expected);
}

// ─── streams ─────────────────────────────────────────────────────────────────

fn event(data: &str) -> String {
    format!("data: {data}\n\n")
}

fn delta(delta: &str) -> String {
    event(&format!(r#"{{"choices":[{{"delta":{delta}}}]}}"#))
}

fn content(text: &str) -> String {
    let text = json::stringify(&Value::from(text)).unwrap();
    delta(&format!(r#"{{"content":{text}}}"#))
}

/// One `chatStream` over these events: the reply and the chunks handed out.
async fn streamed_by(provider: &OpenAiProvider) -> (ProviderResponse, Vec<String>) {
    let chunks = Rc::new(RefCell::new(Vec::new()));
    let seen = chunks.clone();
    let result = provider
        .chat_stream(
            &"sys".into(),
            vec![user("hello")],
            Vec::new(),
            Rc::new(move |c: JsString| seen.borrow_mut().push(c.to_string_lossy())),
            None,
        )
        .await
        .unwrap();
    (result, chunks.take())
}

async fn streamed(vendor: Vendor, events: Vec<String>) -> (ProviderResponse, Vec<String>) {
    let mut events = events;
    events.push(event("[DONE]"));
    let pieces: Vec<&str> = events.iter().map(String::as_str).collect();
    let server = Server::new(vec![sse(&pieces)]);
    streamed_by(&vendor.on(&server)).await
}

/// The chunks a reader sees: reasoning and tool calls arrive as empty ones.
fn visible(chunks: &[String]) -> Vec<&str> {
    chunks
        .iter()
        .map(String::as_str)
        .filter(|c| !c.is_empty())
        .collect()
}

fn with_reasoning(reasoning: &str, text: &str) -> String {
    format!("<reasoning>\n{reasoning}\n</reasoning>\n\n{text}")
}

// ─── fetch stubs ─────────────────────────────────────────────────────────────

fn deps_with(http: Http) -> ProviderDeps {
    ProviderDeps {
        http,
        env: Default::default(),
        spawn_sync: Rc::new(common::Sync::exiting(0)),
    }
}

/// Keeps the URL and method `fetch` was called with and sends the request to the server.
struct Recorded {
    origin: String,
    calls: RefCell<Vec<(String, Option<String>)>>,
}

impl Recorded {
    fn over(server: &Server) -> Rc<Self> {
        Rc::new(Self {
            origin: server.origin(),
            calls: RefCell::default(),
        })
    }
}

impl Fetch for Recorded {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        self.calls
            .borrow_mut()
            .push((url.to_owned(), init.method.clone()));
        let path = url.splitn(4, '/').nth(3).unwrap_or_default();
        sb_net::net::Client::global().fetch(&format!("{}/{path}", self.origin), init)
    }
}

/// A body fed by hand.
#[derive(Default)]
struct Fed {
    chunks: RefCell<VecDeque<Option<Vec<u8>>>>,
    cancelled: Cell<bool>,
}

impl Fed {
    fn send(&self, chunk: String) {
        self.chunks.borrow_mut().push_back(Some(chunk.into_bytes()));
    }

    fn end(&self) {
        self.send(event("[DONE]"));
        self.chunks.borrow_mut().push_back(None);
    }
}

struct FedStream(Rc<Fed>);

impl BodyStream for FedStream {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        let fed = self.0.clone();
        start(async move {
            loop {
                let next = fed.chunks.borrow_mut().pop_front();
                if let Some(next) = next {
                    return Ok(next);
                }
                sleep(1.0).await;
            }
        })
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.0.cancelled.set(true);
        start(async { Ok(()) })
    }
}

/// `vi.fn()` with `mockResolvedValueOnce` and `mockRejectedValueOnce`.
#[derive(Default)]
struct Mock {
    replies: RefCell<VecDeque<Result<Response, Thrown>>>,
    calls: RefCell<Vec<(String, RequestInit)>>,
}

impl Mock {
    fn answering(replies: Vec<Result<Response, Thrown>>) -> Rc<Self> {
        Rc::new(Self {
            replies: RefCell::new(replies.into()),
            calls: RefCell::default(),
        })
    }
}

impl Fetch for Mock {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        self.calls.borrow_mut().push((url.to_owned(), init));
        let reply = self.replies.borrow_mut().pop_front().unwrap();
        start(async move { reply })
    }
}

fn answer(status: f64, body: &Rc<Fed>) -> Result<Response, Thrown> {
    Ok(Response::new(
        status,
        Headers::default(),
        Some(Rc::new(FedStream(body.clone()))),
    ))
}

fn minimax_on(mock: &Rc<Mock>) -> OpenAiProvider {
    minimax::new(
        "test-key",
        MINIMAX.model,
        "https://api.minimax.io/v1",
        deps_with(mock.clone()),
    )
    .unwrap()
}

async fn healthy(provider: &OpenAiProvider) -> bool {
    provider.health_check().unwrap().await.unwrap()
}

// ─── deepseek.test.ts ────────────────────────────────────────────────────────

#[test]
fn deepseek_name_and_capabilities() {
    run(|| async {
        let (name, capabilities) = DEEPSEEK.idle();
        assert_eq!(name, "DeepSeek");
        assert!(!capabilities.vision);
        assert_eq!(capabilities.max_tokens, 8192.0);
    });
}

#[test]
fn deepseek_reasoning_content_is_prepended() {
    run(|| async {
        let data = completion(
            r#"{"content":"The answer is 42.","reasoning_content":"Let me think step by step..."}"#,
            "stop",
            r#"{"prompt_tokens":10,"completion_tokens":20}"#,
        );
        let text = text(&parse(DEEPSEEK, &data).await);
        assert!(text.contains("<reasoning>"));
        assert!(text.contains("Let me think step by step..."));
        assert!(text.contains("The answer is 42."));
    });
}

#[test]
fn deepseek_plain_text_without_reasoning_content() {
    run(|| async {
        let data = completion(r#"{"content":"Simple answer."}"#, "stop", USAGE);
        let text = text(&parse(DEEPSEEK, &data).await);
        assert_eq!(text, "Simple answer.");
        assert!(!text.contains("<reasoning>"));
    });
}

#[test]
fn deepseek_null_reasoning_content() {
    run(|| async {
        let data = completion(
            r#"{"content":"Answer.","reasoning_content":null}"#,
            "stop",
            USAGE,
        );
        assert_eq!(text(&parse(DEEPSEEK, &data).await), "Answer.");
    });
}

#[test]
fn deepseek_captures_cache_hit_tokens() {
    run(|| async {
        let data = completion(
            r#"{"content":"cached"}"#,
            "stop",
            r#"{"prompt_tokens":100,"completion_tokens":50,"total_tokens":150,"prompt_cache_hit_tokens":80,"prompt_cache_miss_tokens":20}"#,
        );
        let result = parse(DEEPSEEK, &data).await;
        assert_eq!(used(&result).cache_read_input_tokens, Some(80.0));
        assert_eq!(used(&result).total_tokens, 150.0);
    });
}

#[test]
fn deepseek_keeps_a_cache_hit_of_zero() {
    run(|| async {
        let reply = |usage: &str| completion(r#"{"content":"x"}"#, "stop", usage);
        let zero = reply(
            r#"{"prompt_tokens":100,"completion_tokens":5,"prompt_cache_hit_tokens":0,"prompt_cache_miss_tokens":100}"#,
        );
        assert_cache(
            used(&parse(DEEPSEEK, &zero).await),
            Some((0.0, DEEPSEEK_FIELD)),
        );
        let none = reply(r#"{"prompt_tokens":100,"completion_tokens":5}"#);
        assert_cache(used(&parse(DEEPSEEK, &none).await), None);
    });
}

#[test]
fn deepseek_calculates_total() {
    run(|| async { total(DEEPSEEK, "test", USAGE, 15.0).await });
}

#[test]
fn deepseek_parses_tool_calls() {
    run(|| async { one_tool_call(DEEPSEEK, "search", r#""{\"q\":\"test\"}""#).await });
}

#[test]
fn deepseek_strips_reasoning_blocks() {
    run(|| async {
        let history = vec![assistant(
            "<reasoning>\nStep 1: think\n</reasoning>\n\nFinal answer.",
        )];
        let built = wire(DEEPSEEK, "system", history).await;
        assert_eq!(
            string(by_role(&built, "assistant"), "content").unwrap(),
            "Final answer."
        );
    });
}

#[test]
fn deepseek_preserves_messages_without_reasoning() {
    run(|| async {
        let built = wire(DEEPSEEK, "system", vec![assistant("Plain answer.")]).await;
        assert_eq!(
            string(by_role(&built, "assistant"), "content").unwrap(),
            "Plain answer."
        );
    });
}

fn tool_turn(content: &str) -> Vec<ConversationMessage> {
    vec![
        user("read it"),
        calling(
            content,
            vec![call("call_1", "file_read", r#"{"path":"a.cs"}"#, None)],
        ),
        results(&[("call_1", "ok")]),
    ]
}

#[test]
fn deepseek_echoes_retained_reasoning() {
    run(|| async {
        let turn = tool_turn("<reasoning>\nI should read the file first.\n</reasoning>\n\n");
        let built = wire(REASONER, "system", turn).await;
        let sent = by_role(&built, "assistant");
        assert_eq!(
            string(sent, "reasoning_content").unwrap(),
            "I should read the file first."
        );
        assert!(
            !string(sent, "content")
                .unwrap_or_default()
                .contains("<reasoning>")
        );
    });
}

#[test]
fn deepseek_placeholder_for_unretained_reasoning() {
    run(|| async {
        let built = wire(REASONER, "system", tool_turn("")).await;
        let reasoning = string(by_role(&built, "assistant"), "reasoning_content").unwrap();
        assert!(!reasoning.is_empty());
    });
}

#[test]
fn deepseek_non_thinking_tool_turn_has_no_reasoning_field() {
    run(|| async {
        let built = wire(DEEPSEEK, "system", tool_turn("Reading it.")).await;
        assert_eq!(by_role(&built, "assistant").get("reasoning_content"), None);
    });
}

// ─── fireworks.test.ts ───────────────────────────────────────────────────────

#[test]
fn fireworks_name_and_capabilities() {
    run(|| async {
        let (name, capabilities) = FIREWORKS.idle();
        assert_eq!(name, "Fireworks AI");
        assert_eq!(capabilities.max_tokens, 4096.0);
        assert!(!capabilities.vision);
        assert!(capabilities.tool_calling);
    });
}

#[test]
fn fireworks_uses_api_total_tokens() {
    run(|| async {
        let usage = r#"{"prompt_tokens":10,"completion_tokens":5,"total_tokens":20}"#;
        total(FIREWORKS, "Hello from Fireworks", usage, 20.0).await;
    });
}

#[test]
fn fireworks_calculates_total() {
    run(|| async { total(FIREWORKS, "test", USAGE, 15.0).await });
}

#[test]
fn fireworks_parses_tool_calls() {
    run(|| async { one_tool_call(FIREWORKS, "generate", r#""{\"prompt\":\"hello\"}""#).await });
}

// ─── gemini.test.ts ──────────────────────────────────────────────────────────

#[test]
fn gemini_name() {
    run(|| async { assert_eq!(GEMINI.idle().0, "Google Gemini") });
}

const EXTRA: &str = r#"{"extra_content":{"google":{"thought_signature":"abc123"}}}"#;

#[test]
fn gemini_captures_extra_content() {
    run(|| async {
        let message = r#"{"content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"get_weather","arguments":"{\"city\":\"Istanbul\"}"},"extra_content":{"google":{"thought_signature":"abc123"}}}]}"#;
        let result = parse(GEMINI, &completion(message, "tool_calls", USAGE)).await;
        assert_eq!(result.tool_calls.len(), 1);
        assert_eq!(result.tool_calls[0].provider_metadata, Some(object(EXTRA)));
    });
}

#[test]
fn gemini_without_extra_content() {
    run(|| async {
        let message = r#"{"content":"Hello","tool_calls":[{"id":"call_2","type":"function","function":{"name":"say_hello","arguments":"{}"}}]}"#;
        let result = parse(GEMINI, &completion(message, "tool_calls", USAGE)).await;
        assert_eq!(result.tool_calls.len(), 1);
        assert_eq!(result.tool_calls[0].provider_metadata, None);
    });
}

#[test]
fn gemini_text_only_response() {
    run(|| async {
        let data = completion(r#"{"content":"Just text, no tools"}"#, "stop", USAGE);
        let result = parse(GEMINI, &data).await;
        assert_eq!(text(&result), "Just text, no tools");
        assert_eq!(result.tool_calls.len(), 0);
    });
}

async fn gemini_echo(tool_call: ToolCall, signature: &str) {
    let built = wire(GEMINI, "System", vec![calling("", vec![tool_call])]).await;
    let calls = array(built[1].get("tool_calls"));
    assert_eq!(calls.len(), 1);
    let expected = parsed(&format!(
        r#"{{"google":{{"thought_signature":"{signature}"}}}}"#
    ));
    assert_eq!(calls[0].get("extra_content"), Some(&expected));
}

#[test]
fn gemini_echoes_extra_content() {
    run(|| async {
        let kept = call(
            "call_1",
            "get_weather",
            r#"{"city":"Istanbul"}"#,
            Some(EXTRA),
        );
        gemini_echo(kept, "abc123").await;
    });
}

#[test]
fn gemini_injects_a_dummy_thought_signature() {
    run(|| async {
        gemini_echo(
            call("call_2", "say_hello", "{}", None),
            "skip_thought_signature_validator",
        )
        .await;
    });
}

#[test]
fn gemini_keeps_the_cache_share() {
    run(|| async { cache_shares(GEMINI).await });
}

#[test]
fn gemini_stream_reads_the_cache_share() {
    run(|| async {
        for cached in [0.0, 12.0] {
            let last = format!(
                r#"{{"choices":[{{"delta":{{}},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":20,"completion_tokens":2,"prompt_tokens_details":{{"cached_tokens":{cached}}}}}}}"#
            );
            let (result, _) = streamed(GEMINI, vec![content("hi"), event(&last)]).await;
            assert_eq!(used(&result).input_tokens, 20.0);
            assert_cache(used(&result), Some((cached, OPENAI_FIELD)));
        }
    });
}

// ─── groq.test.ts ────────────────────────────────────────────────────────────

#[test]
fn groq_name_and_capabilities() {
    run(|| async {
        let (name, capabilities) = GROQ.idle();
        assert_eq!(name, "Groq");
        assert_eq!(capabilities.max_tokens, 8192.0);
        assert!(!capabilities.vision);
    });
}

#[test]
fn groq_logs_the_request_id() {
    run(|| async {
        let id = "req_01jbd6g2qdfw2adyrt2az8hz4w";
        let data = format!(
            r#"{{"choices":[{{"message":{{"content":"Fast response"}},"finish_reason":"stop"}}],"usage":{USAGE},"x_groq":{{"id":"{id}"}}}}"#
        );
        parse(GROQ, &data).await;
        let logged = sb_log::logger::get_log_ring_buffer().iter().any(|entry| {
            entry.level == Level::Debug
                && entry.message.to_string_lossy() == "Groq request"
                && entry.meta.as_ref().is_some_and(|meta| {
                    let mut meta = meta.clone();
                    meta.remove("service");
                    Value::Object(meta) == parsed(&format!(r#"{{"requestId":"{id}"}}"#))
                })
        });
        assert!(logged);
    });
}

#[test]
fn groq_parses_without_x_groq() {
    run(|| async {
        let data = completion(r#"{"content":"No metadata"}"#, "stop", USAGE);
        assert_eq!(text(&parse(GROQ, &data).await), "No metadata");
    });
}

#[test]
fn groq_parses_tool_calls() {
    run(|| async { one_tool_call(GROQ, "test", r#""{}""#).await });
}

// ─── kimi.test.ts ────────────────────────────────────────────────────────────

#[test]
fn kimi_name_and_capabilities() {
    run(|| async {
        let (name, capabilities) = KIMI.idle();
        assert_eq!(name, "Kimi (Moonshot)");
        assert_eq!(capabilities.max_tokens, 16384.0);
        assert!(capabilities.vision);
        assert!(capabilities.tool_calling);
        assert!(capabilities.system_prompt);
    });
}

#[test]
fn kimi_default_model_and_base_url() {
    run(|| async {
        let server = Server::new(Vec::new());
        let provider = kimi::new(
            "test-key",
            KIMI.model,
            "https://api.kimi.com/coding/v1",
            server.deps(),
        )
        .unwrap();
        assert_eq!(provider.name(), "Kimi (Moonshot)");
    });
}

#[test]
fn kimi_custom_model_and_base_url() {
    run(|| async {
        let server = Server::new(Vec::new());
        let provider = kimi::new(
            "test-key",
            "kimi-k2.5",
            "https://api.moonshot.ai/v1",
            server.deps(),
        )
        .unwrap();
        assert_eq!(provider.name(), "Kimi (Moonshot)");
    });
}

#[test]
fn kimi_text_without_reasoning() {
    run(|| async {
        let data = completion(r#"{"content":"Hello from Kimi"}"#, "stop", USAGE);
        let result = parse(KIMI, &data).await;
        assert_eq!(text(&result), "Hello from Kimi");
        assert!(!text(&result).contains("<reasoning>"));
        assert_eq!(result.stop_reason, StopReason::EndTurn);
    });
}

async fn kimi_text(reasoning: &str) -> String {
    let message = format!(r#"{{"content":"Hello","reasoning_content":{reasoning}}}"#);
    text(&parse(KIMI, &completion(&message, "stop", USAGE)).await)
}

#[test]
fn kimi_embeds_reasoning_content() {
    run(|| async {
        let text = kimi_text(r#""I think this is a greeting""#).await;
        assert!(text.contains("<reasoning>"));
        assert!(text.contains("I think this is a greeting"));
        assert!(text.contains("Hello"));
    });
}

#[test]
fn kimi_does_not_embed_empty_reasoning() {
    run(|| async {
        let text = kimi_text(r#""""#).await;
        assert_eq!(text, "Hello");
        assert!(!text.contains("<reasoning>"));
    });
}

#[test]
fn kimi_does_not_embed_null_reasoning() {
    run(|| async { assert_eq!(kimi_text("null").await, "Hello") });
}

#[test]
fn kimi_reasoning_on_tool_call_metadata() {
    run(|| async {
        let message = r#"{"content":null,"reasoning_content":"thinking about tools","tool_calls":[{"id":"tc1","type":"function","function":{"name":"test_tool","arguments":"{}"}}]}"#;
        let result = parse(KIMI, &completion(message, "tool_calls", USAGE)).await;
        let metadata = result.tool_calls[0].provider_metadata.as_ref().unwrap();
        assert_eq!(
            metadata.get("reasoning_content"),
            Some(&"thinking about tools".into())
        );
    });
}

#[test]
fn kimi_reasoning_only_on_the_first_tool_call() {
    run(|| async {
        let message = r#"{"content":null,"reasoning_content":"my reasoning","tool_calls":[{"id":"tc1","type":"function","function":{"name":"tool_a","arguments":"{}"}},{"id":"tc2","type":"function","function":{"name":"tool_b","arguments":"{}"}}]}"#;
        let result = parse(KIMI, &completion(message, "tool_calls", USAGE)).await;
        let metadata = result.tool_calls[0].provider_metadata.as_ref().unwrap();
        assert_eq!(
            metadata.get("reasoning_content"),
            Some(&"my reasoning".into())
        );
        assert_eq!(result.tool_calls[1].provider_metadata, None);
    });
}

async fn kimi_assistant(message: ConversationMessage, thanks: bool) -> Value {
    let mut history = vec![user("hi"), message];
    if thanks {
        history.push(user("thanks"));
    }
    let built = wire(KIMI, "system prompt", history).await;
    by_role(&built, "assistant").clone()
}

#[test]
fn kimi_extracts_reasoning_from_assistant_text() {
    run(|| async {
        let message = assistant("<reasoning>\nI am thinking deeply\n</reasoning>\n\nHello there!");
        let sent = kimi_assistant(message, true).await;
        assert_eq!(
            string(&sent, "reasoning_content").unwrap(),
            "I am thinking deeply"
        );
        assert_eq!(string(&sent, "content").unwrap(), "Hello there!");
    });
}

#[test]
fn kimi_null_content_when_only_reasoning() {
    run(|| async {
        let message = assistant("<reasoning>\nonly thinking\n</reasoning>\n\n");
        let sent = kimi_assistant(message, false).await;
        assert_eq!(string(&sent, "reasoning_content").unwrap(), "only thinking");
        assert_eq!(sent.get("content"), Some(&Value::Null));
    });
}

#[test]
fn kimi_omits_reasoning_on_plain_text() {
    run(|| async {
        let sent = kimi_assistant(assistant("Just a plain response"), false).await;
        assert_eq!(string(&sent, "content").unwrap(), "Just a plain response");
        assert_eq!(sent.get("reasoning_content"), None);
    });
}

fn test_tool(content: &str) -> ConversationMessage {
    calling(content, vec![call("tc1", "test_tool", "{}", None)])
}

#[test]
fn kimi_dot_fallback_for_tool_calls() {
    run(|| async {
        let sent = kimi_assistant(test_tool("calling tool"), false).await;
        assert_eq!(string(&sent, "reasoning_content").unwrap(), ".");
    });
}

#[test]
fn kimi_extracts_reasoning_for_tool_calls() {
    run(|| async {
        let message = test_tool("<reasoning>\nI should use a tool\n</reasoning>\n\ncalling tool");
        let sent = kimi_assistant(message, false).await;
        assert_eq!(
            string(&sent, "reasoning_content").unwrap(),
            "I should use a tool"
        );
        assert_eq!(string(&sent, "content").unwrap(), "calling tool");
    });
}

#[test]
fn kimi_leaves_user_messages() {
    run(|| async {
        let history = vec![user("hi <reasoning>not a block</reasoning>")];
        let built = wire(KIMI, "system prompt", history).await;
        assert!(
            string(by_role(&built, "user"), "content")
                .unwrap()
                .contains("<reasoning>")
        );
    });
}

#[test]
fn kimi_keeps_the_cache_share() {
    run(|| async { cache_shares(KIMI).await });
}

// ─── minimax.test.ts ─────────────────────────────────────────────────────────

#[test]
fn minimax_name_and_capabilities() {
    run(|| async {
        let (name, capabilities) = MINIMAX.idle();
        assert_eq!(name, "MiniMax");
        assert_eq!(capabilities.max_tokens, 131_072.0);
        assert!(!capabilities.vision);
        assert!(capabilities.tool_calling);
    });
}

#[test]
fn minimax_reasoning_details_are_prepended() {
    run(|| async {
        let data = completion(
            r#"{"content":"The answer is 7.","reasoning_details":"First, I need to add 3 + 4..."}"#,
            "stop",
            USAGE,
        );
        let text = text(&parse(MINIMAX, &data).await);
        assert!(text.contains("<reasoning>"));
        assert!(text.contains("First, I need to add 3 + 4..."));
        assert!(text.contains("The answer is 7."));
    });
}

#[test]
fn minimax_plain_text_without_reasoning_details() {
    run(|| async {
        let data = completion(r#"{"content":"Simple answer."}"#, "stop", USAGE);
        assert_eq!(text(&parse(MINIMAX, &data).await), "Simple answer.");
    });
}

#[test]
fn minimax_null_reasoning_details() {
    run(|| async {
        let data = completion(
            r#"{"content":"Answer.","reasoning_details":null}"#,
            "stop",
            USAGE,
        );
        assert_eq!(text(&parse(MINIMAX, &data).await), "Answer.");
    });
}

#[test]
fn minimax_uses_api_total_tokens() {
    run(|| async {
        let usage = r#"{"prompt_tokens":10,"completion_tokens":5,"total_tokens":20}"#;
        total(MINIMAX, "test", usage, 20.0).await;
    });
}

#[test]
fn minimax_calculates_total() {
    run(|| async { total(MINIMAX, "test", USAGE, 15.0).await });
}

#[test]
fn minimax_parses_tool_calls() {
    run(|| async { one_tool_call(MINIMAX, "calc", r#""{\"x\":1}""#).await });
}

#[test]
fn minimax_stream_reasoning_details() {
    run(|| async {
        let events = vec![delta(r#"{"reasoning_details":"thinking..."}"#)];
        let (result, chunks) = streamed(MINIMAX, events).await;
        assert_eq!(text(&result), with_reasoning("thinking...", ""));
        // The reasoning says the model is alive and shows nothing.
        assert_eq!(chunks, [""]);
    });
}

#[test]
fn minimax_stream_empty_reasoning_details() {
    run(|| async {
        let events = vec![delta(r#"{"reasoning_details":""}"#)];
        let (result, chunks) = streamed(MINIMAX, events).await;
        assert_eq!(text(&result), "");
        assert!(chunks.is_empty());
    });
}

#[test]
fn minimax_stream_passes_content_through() {
    run(|| async {
        let (result, chunks) = streamed(MINIMAX, vec![content("hello world")]).await;
        assert_eq!(chunks, ["hello world"]);
        assert_eq!(text(&result), "hello world");
    });
}

#[test]
fn minimax_stream_suppresses_the_think_tag() {
    run(|| async {
        let (_, chunks) = streamed(MINIMAX, vec![content("<think>")]).await;
        assert!(visible(&chunks).is_empty());
    });
}

#[test]
fn minimax_stream_routes_think_content_to_reasoning() {
    run(|| async {
        let events = vec![
            content("<think>"),
            content("I need to analyze..."),
            content("</think>"),
            content("Here is the answer"),
        ];
        let (result, chunks) = streamed(MINIMAX, events).await;
        assert_eq!(visible(&chunks), ["Here is the answer"]);
        assert_eq!(
            text(&result),
            // The close tag comes after the block has ended, so it is in neither.
            with_reasoning("<think>I need to analyze...", "Here is the answer")
        );
    });
}

#[test]
fn minimax_stream_text_after_the_close_tag() {
    run(|| async {
        let events = vec![
            content("<think>"),
            content("reasoning..."),
            content("</think>\nHere is my answer"),
        ];
        let (_, chunks) = streamed(MINIMAX, events).await;
        assert_eq!(visible(&chunks), ["Here is my answer"]);
    });
}

#[test]
fn minimax_stream_whole_block_in_one_chunk() {
    run(|| async {
        let events = vec![content("<think>reasoning</think>Hello")];
        let (_, chunks) = streamed(MINIMAX, events).await;
        assert_eq!(visible(&chunks), ["Hello"]);
    });
}

#[test]
fn minimax_stream_does_not_double_emit() {
    run(|| async {
        let events = vec![content("<think>reasoning</think>Hello")];
        let (result, chunks) = streamed(MINIMAX, events).await;
        assert_eq!(visible(&chunks), ["Hello"]);
        assert_eq!(
            text(&result),
            with_reasoning("<think>reasoning</think>", "Hello")
        );
    });
}

#[test]
fn minimax_stream_new_state_starts_outside_a_think_block() {
    run(|| async {
        let first = event(r#"{"choices":[{"delta":{"content":"<think>"}}]}"#);
        let inside = content("still inside");
        let second = content("visible");
        let server = Server::new(vec![sse(&[&first, &inside]), sse(&[&second])]);
        let provider = MINIMAX.on(&server);
        let (_, chunks) = streamed_by(&provider).await;
        assert!(visible(&chunks).is_empty());
        let (_, chunks) = streamed_by(&provider).await;
        assert_eq!(chunks, ["visible"]);
    });
}

type Running = Task<Result<ProviderResponse, AppError>>;
type Chunks = Rc<RefCell<Vec<String>>>;

async fn settle() {
    sleep(30.0).await;
}

fn stream_of(provider: &OpenAiProvider, prompt: &'static str) -> (Running, Chunks) {
    let provider = provider.clone();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let into = seen.clone();
    let running = start(async move {
        provider
            .chat_stream(
                &"sys".into(),
                vec![user(prompt)],
                Vec::new(),
                Rc::new(move |c: JsString| into.borrow_mut().push(c.to_string_lossy())),
                None,
            )
            .await
    });
    (running, seen)
}

#[test]
fn minimax_concurrent_streams_keep_their_think_state() {
    run(|| async {
        let (a, b) = (Rc::new(Fed::default()), Rc::new(Fed::default()));
        let mock = Mock::answering(vec![answer(200.0, &a), answer(200.0, &b)]);
        let shared = minimax_on(&mock);

        let (stream_a, seen_a) = stream_of(&shared, "a");
        settle().await;
        let (stream_b, seen_b) = stream_of(&shared, "b");
        settle().await;

        a.send(content("<think>"));
        settle().await;
        b.send(content("Answer B"));
        settle().await;
        a.send(content("still thinking"));
        settle().await;
        a.send(content("</think>Answer A"));
        a.end();
        b.end();

        let result_a = stream_a.await.unwrap();
        let result_b = stream_b.await.unwrap();
        assert_eq!(text(&result_b), "Answer B");
        assert!(seen_b.borrow().iter().any(|c| c == "Answer B"));
        assert!(text(&result_a).ends_with("Answer A"));
        assert!(!seen_a.borrow().concat().contains("still thinking"));
    });
}

#[test]
fn minimax_health_check_true_and_cancels_the_body() {
    run(|| async {
        let body = Rc::new(Fed::default());
        let mock = Mock::answering(vec![answer(200.0, &body)]);
        assert!(healthy(&minimax_on(&mock)).await);
        assert!(body.cancelled.get());
        assert!(mock.calls.borrow()[0].0.contains("/chat/completions"));
    });
}

#[test]
fn minimax_health_check_false_on_non_2xx() {
    run(|| async {
        let mock = Mock::answering(vec![Ok(Response::new(401.0, Headers::default(), None))]);
        assert!(!healthy(&minimax_on(&mock)).await);
    });
}

#[test]
fn minimax_health_check_false_on_network_error() {
    run(|| async {
        let mock = Mock::answering(vec![Err(Thrown::type_error("network timeout"))]);
        assert!(!healthy(&minimax_on(&mock)).await);
    });
}

#[test]
fn minimax_health_check_payload() {
    run(|| async {
        let server = Server::new(vec![json_reply(200, "{}")]);
        healthy(&MINIMAX.on(&server)).await;
        let sent = server.bodies().remove(0);
        assert_eq!(sent.get("max_tokens").and_then(Value::as_number), Some(1.0));
        assert_eq!(string(&sent, "model").unwrap(), "MiniMax-M2.7");
    });
}

#[test]
fn minimax_keeps_the_cache_share() {
    run(|| async { cache_shares(MINIMAX).await });
}

// ─── mistral.test.ts, qwen.test.ts ───────────────────────────────────────────

fn tool(name: &str, description: &str) -> ToolDefinition {
    ToolDefinition {
        name: name.to_owned(),
        description: description.to_owned(),
        input_schema: object("{}"),
    }
}

fn wire_tools(name: &str, description: &str) -> Value {
    parsed(&format!(
        r#"[{{"type":"function","function":{{"name":"{name}","description":"{description}","parameters":{{}}}}}}]"#
    ))
}

fn system_only() -> Value {
    parsed(r#"[{"role":"system","content":"test"}]"#)
}

#[test]
fn mistral_name_and_capabilities() {
    run(|| async {
        let (name, capabilities) = MISTRAL.idle();
        assert_eq!(name, "Mistral");
        assert_eq!(capabilities.max_tokens, 8192.0);
        assert!(!capabilities.vision);
        assert!(capabilities.tool_calling);
    });
}

#[test]
fn mistral_safe_prompt_off() {
    run(|| async {
        let sent = body(MISTRAL, "test", Vec::new(), Vec::new()).await;
        assert_eq!(sent.get("safe_prompt"), Some(&Value::Bool(false)));
    });
}

#[test]
fn mistral_preserves_standard_fields() {
    run(|| async {
        let sent = body(MISTRAL, "test", Vec::new(), Vec::new()).await;
        assert!(sent.get("model").is_some());
        assert_eq!(sent.get("messages"), Some(&system_only()));
        assert_eq!(
            sent.get("max_tokens").and_then(Value::as_number),
            Some(8192.0)
        );
    });
}

#[test]
fn mistral_includes_tools() {
    run(|| async {
        let sent = body(MISTRAL, "test", Vec::new(), vec![tool("test", "test")]).await;
        assert_eq!(sent.get("tools"), Some(&wire_tools("test", "test")));
        assert_eq!(sent.get("safe_prompt"), Some(&Value::Bool(false)));
    });
}

#[test]
fn qwen_name_and_capabilities() {
    run(|| async {
        let (name, capabilities) = QWEN.idle();
        assert_eq!(name, "Qwen (Alibaba)");
        assert_eq!(capabilities.max_tokens, 8192.0);
        assert!(!capabilities.vision);
    });
}

#[test]
fn qwen_result_format() {
    run(|| async {
        let sent = body(QWEN, "test", Vec::new(), Vec::new()).await;
        assert_eq!(string(&sent, "result_format").unwrap(), "message");
    });
}

#[test]
fn qwen_search_off() {
    run(|| async {
        let sent = body(QWEN, "test", Vec::new(), Vec::new()).await;
        assert_eq!(sent.get("enable_search"), Some(&Value::Bool(false)));
    });
}

#[test]
fn qwen_preserves_standard_fields() {
    run(|| async {
        let sent = body(QWEN, "test", Vec::new(), Vec::new()).await;
        assert!(sent.get("model").is_some());
        assert_eq!(sent.get("messages"), Some(&system_only()));
    });
}

#[test]
fn qwen_includes_tools() {
    run(|| async {
        let sent = body(QWEN, "test", Vec::new(), vec![tool("search", "Search")]).await;
        assert_eq!(sent.get("tools"), Some(&wire_tools("search", "Search")));
        assert_eq!(string(&sent, "result_format").unwrap(), "message");
    });
}

// ─── ollama.test.ts ──────────────────────────────────────────────────────────

const OLLAMA_MODEL: &str = "llama3.3";

fn ollama(server: &Server) -> OllamaProvider {
    OllamaProvider::new(OLLAMA_MODEL, &server.origin(), server.http())
}

async fn ollama_chat(
    reply: Reply,
    prompt: &str,
    tools: Vec<ToolDefinition>,
) -> Result<ProviderResponse, AppError> {
    let server = Server::new(vec![reply]);
    ollama(&server)
        .chat(&"sys".into(), vec![user(prompt)], tools, None)
        .await
}

#[test]
fn ollama_first_response_budget() {
    run(|| async {
        let server = Server::new(Vec::new());
        let budget = ollama(&server)
            .capabilities()
            .first_response_timeout_ms
            .unwrap();
        assert!(budget >= DEFAULT_LLM_STREAM_INITIAL_TIMEOUT_MS);
        assert!(budget > DEFAULT_LLM_PROVIDER_FIRST_RESPONSE_TIMEOUT_MS);
    });
}

#[test]
fn ollama_sends_the_request() {
    run(|| async {
        let server = Server::new(vec![json_reply(
            200,
            r#"{"message":{"content":"Hello from Llama"},"prompt_eval_count":80,"eval_count":40}"#,
        )]);
        let recorded = Recorded::over(&server);
        let provider = OllamaProvider::new("llama3.1", "http://localhost:11434", recorded.clone());
        provider
            .chat(&"System".into(), vec![user("Hi")], Vec::new(), None)
            .await
            .unwrap();
        assert_eq!(
            *recorded.calls.borrow(),
            [(
                "http://localhost:11434/api/chat".to_owned(),
                Some("POST".to_owned())
            )]
        );
        let sent = server.bodies().remove(0);
        assert_eq!(string(&sent, "model").unwrap(), "llama3.1");
        assert_eq!(sent.get("stream"), Some(&Value::Bool(false)));
        assert_eq!(
            array(sent.get("messages"))[0],
            parsed(r#"{"role":"system","content":"System"}"#)
        );
    });
}

#[test]
fn ollama_parses_text() {
    run(|| async {
        let reply = json_reply(
            200,
            r#"{"message":{"content":"Response text"},"prompt_eval_count":50,"eval_count":25}"#,
        );
        let result = ollama_chat(reply, "Hi", Vec::new()).await.unwrap();
        assert_eq!(text(&result), "Response text");
        assert!(result.tool_calls.is_empty());
        assert_eq!(result.stop_reason, StopReason::EndTurn);
        assert_eq!(used(&result).input_tokens, 50.0);
        assert_eq!(used(&result).output_tokens, 25.0);
    });
}

#[test]
fn ollama_parses_a_tool_call() {
    run(|| async {
        let reply = json_reply(
            200,
            r#"{"message":{"content":"","tool_calls":[{"function":{"name":"file_read","arguments":{"path":"/test.cs"}}}]},"prompt_eval_count":100,"eval_count":20}"#,
        );
        let result = ollama_chat(reply, "read", vec![tool("file_read", "Read")])
            .await
            .unwrap();
        assert_eq!(result.tool_calls.len(), 1);
        assert_eq!(result.tool_calls[0].name, "file_read");
        assert_eq!(
            result.tool_calls[0].input,
            object(r#"{"path":"/test.cs"}"#).into()
        );
        assert_eq!(result.stop_reason, StopReason::ToolUse);
    });
}

#[test]
fn ollama_cut_off_answer_is_max_tokens() {
    run(|| async {
        let reply = json_reply(
            200,
            r#"{"message":{"content":"public class Half"},"done_reason":"length","prompt_eval_count":100,"eval_count":4096}"#,
        );
        let result = ollama_chat(reply, "write it", Vec::new()).await.unwrap();
        assert_eq!(result.stop_reason, StopReason::MaxTokens);
    });
}

#[test]
fn ollama_throws_on_api_error() {
    run(|| async {
        let reply = json_reply(500, "Model not found");
        let error = ollama_chat(reply, "Hi", Vec::new()).await.unwrap_err();
        assert!(error.message.contains("Ollama API error 500"));
    });
}

#[test]
fn ollama_missing_usage_counts() {
    run(|| async {
        let reply = json_reply(200, r#"{"message":{"content":"Ok"}}"#);
        let result = ollama_chat(reply, "Hi", Vec::new()).await.unwrap();
        assert_eq!(used(&result).input_tokens, 0.0);
        assert_eq!(used(&result).output_tokens, 0.0);
    });
}

// ─── opencode.test.ts ────────────────────────────────────────────────────────

/// The original's fake key, joined from two pieces.
fn fake_key() -> String {
    ["sk-", "test"].concat()
}

#[test]
fn opencode_name_and_capabilities() {
    run(|| async {
        let (name, capabilities) = OPENCODE.idle();
        assert_eq!(name, "OpenCode (Zen/Go)");
        assert_eq!(capabilities.max_tokens, 16_384.0);
        assert!(capabilities.streaming);
        assert!(capabilities.tool_calling);
        assert!(capabilities.vision);
        assert!(capabilities.system_prompt);
        assert_eq!(capabilities.context_window, Some(128_000.0));
    });
}

#[test]
fn opencode_default_model_and_base_url() {
    run(|| async {
        let server = Server::new(Vec::new());
        let provider = opencode_new(
            "test-key",
            OPENCODE.model,
            opencode::OPENCODE_ZEN_BASE_URL,
            server.deps(),
        )
        .unwrap();
        assert_eq!(provider.name(), "OpenCode (Zen/Go)");
    });
}

#[test]
fn opencode_custom_model_and_base_url() {
    run(|| async {
        let server = Server::new(Vec::new());
        let provider = opencode_new(
            "test-key",
            "opencode/gpt-5.5",
            "https://custom.opencode.ai/v1",
            server.deps(),
        )
        .unwrap();
        assert_eq!(provider.name(), "OpenCode (Zen/Go)");
    });
}

async fn sent_model(vendor: Vendor) -> String {
    let sent = body(vendor, "sys", vec![user("hi")], Vec::new()).await;
    string(&sent, "model").unwrap()
}

#[test]
fn opencode_strips_the_model_prefix() {
    run(|| async {
        let vendor = OPENCODE.with_model("opencode/deepseek-v4-flash");
        assert_eq!(sent_model(vendor).await, "deepseek-v4-flash");
    });
}

#[test]
fn opencode_bare_model_passes_through() {
    run(|| async {
        let vendor = OPENCODE.with_model("qwen3.6-plus");
        assert_eq!(sent_model(vendor).await, "qwen3.6-plus");
        assert_eq!(sent_model(OPENCODE).await, "qwen3.6-plus");
    });
}

fn header(request: &Request, name: &str) -> Option<String> {
    request
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.clone())
}

/// The headers of one `chat`.
async fn headers_of(provider: &OpenAiProvider, server: &Server) -> Request {
    provider
        .chat(&"sys".into(), vec![user("hi")], Vec::new(), None)
        .await
        .unwrap();
    server.requests().remove(0)
}

fn is_session_id(id: &str) -> bool {
    sb_js::len16(id) == 36
        && id
            .chars()
            .all(|c| c == '-' || matches!(c, '0'..='9' | 'a'..='f'))
}

#[test]
fn opencode_sends_a_stable_session_id() {
    run(|| async {
        let server = Server::new(vec![ok_reply()]);
        let make =
            || opencode_new(&fake_key(), OPENCODE.model, &server.origin(), server.deps()).unwrap();
        let session = |request: &Request| header(request, "x-opencode-session").unwrap();
        let provider = make();
        let first = session(&headers_of(&provider, &server).await);
        assert!(is_session_id(&first), "{first}");
        assert_eq!(session(&headers_of(&provider, &server).await), first);
        assert_ne!(session(&headers_of(&make(), &server).await), first);
    });
}

#[test]
fn opencode_user_agent_header() {
    run(|| async {
        let server = Server::new(vec![ok_reply()]);
        let request = headers_of(&OPENCODE.on(&server), &server).await;
        assert_eq!(header(&request, "User-Agent").unwrap(), "Strada.Brain/1.0");
        assert_eq!(
            header(&request, "Authorization").unwrap(),
            "Bearer test-key"
        );
    });
}

#[test]
fn opencode_max_tokens_override() {
    let env = |value: &str| {
        [("OPENCODE_MAX_TOKENS".to_owned(), value.to_owned())]
            .into_iter()
            .collect()
    };
    assert_eq!(opencode::max_tokens_from(&env("0.5")), 16_384.0);
    assert_eq!(opencode::max_tokens_from(&env("4096.9")), 4096.0);
}

/// `build(msg)` of the original: the message after the system prompt.
async fn built_one(message: ConversationMessage) -> Value {
    wire(OPENCODE, "sys", vec![message]).await.remove(1)
}

fn read_foo(metadata: Option<&str>) -> Vec<ToolCall> {
    vec![call(
        "call_1",
        "file_read",
        r#"{"path":"Assets/Foo.cs"}"#,
        metadata,
    )]
}

#[test]
fn opencode_reasoning_from_provider_metadata() {
    run(|| async {
        let metadata = r#"{"reasoning_content":"I should read it."}"#;
        let sent = built_one(calling("Reading.", read_foo(Some(metadata)))).await;
        assert_eq!(
            string(&sent, "reasoning_content").unwrap(),
            "I should read it."
        );
        assert_eq!(array(sent.get("tool_calls")).len(), 1);
    });
}

#[test]
fn opencode_reasoning_from_the_text_block() {
    run(|| async {
        let message = calling(
            "<reasoning>\nthink hard\n</reasoning>\n\nReading.",
            read_foo(None),
        );
        let sent = built_one(message).await;
        assert_eq!(string(&sent, "reasoning_content").unwrap(), "think hard");
    });
}

#[test]
fn opencode_tool_turn_always_has_reasoning() {
    run(|| async {
        let sent = built_one(calling("", read_foo(None))).await;
        assert!(!string(&sent, "reasoning_content").unwrap().is_empty());
    });
}

#[test]
fn opencode_plain_turn_is_untouched() {
    run(|| async {
        let sent = built_one(assistant("Done.")).await;
        assert_eq!(sent.get("reasoning_content"), None);
    });
}

fn reads(id: &str, path: &str) -> ToolCall {
    call(id, "file_read", &format!(r#"{{"path":"{path}"}}"#), None)
}

fn roles(messages: &[Value]) -> Vec<String> {
    messages.iter().map(role).collect()
}

#[test]
fn opencode_fills_a_dangling_tool_call() {
    run(|| async {
        let history = vec![
            user("go"),
            calling("", vec![reads("call_a", "a"), reads("call_b", "b")]),
            results(&[("call_a", "A")]),
            assistant("next"),
        ];
        let out = wire(OPENCODE, "sys", history).await;
        let shape: Vec<String> = out
            .iter()
            .map(|m| match string(m, "tool_call_id") {
                Some(id) => format!("{}:{id}", role(m)),
                None => role(m),
            })
            .collect();
        assert_eq!(
            shape,
            [
                "system",
                "user",
                "assistant",
                "tool:call_a",
                "tool:call_b",
                "assistant"
            ]
        );
        assert!(
            string(&out[4], "content")
                .unwrap()
                .contains("no result was recorded")
        );
    });
}

#[test]
fn opencode_orphan_tool_result_becomes_user_text() {
    run(|| async {
        let history = vec![
            results(&[("call_gone", "the file said X")]),
            calling("", vec![reads("call_a", "a")]),
            results(&[("call_a", "A"), ("call_stale", "S")]),
        ];
        let out = wire(OPENCODE, "sys", history).await;
        assert_eq!(roles(&out), ["system", "user", "assistant", "tool", "user"]);
        let first = string(&out[1], "content").unwrap();
        assert!(first.contains("call_gone"));
        assert!(first.contains("the file said X"));
        assert!(string(&out[4], "content").unwrap().contains("call_stale"));
    });
}

#[test]
fn opencode_leaves_an_answered_turn() {
    run(|| async {
        let history = vec![
            user("go"),
            calling("", vec![reads("call_a", "a")]),
            results(&[("call_a", "A")]),
        ];
        let out = wire(OPENCODE, "sys", history).await;
        assert_eq!(roles(&out), ["system", "user", "assistant", "tool"]);
    });
}

fn deep_seek_usage(hit: u32, miss: u32) -> String {
    format!(
        r#"{{"prompt_tokens":1520,"completion_tokens":84,"total_tokens":1604,"prompt_cache_hit_tokens":{hit},"prompt_cache_miss_tokens":{miss},"completion_tokens_details":{{"reasoning_tokens":40}}}}"#
    )
}

fn expected_usage(cached: f64) -> TokenUsage {
    TokenUsage {
        input_tokens: 1520.0,
        output_tokens: 84.0,
        total_tokens: 1604.0,
        cache_read_input_tokens: Some(cached),
        cache_read_field: Some(DEEPSEEK_FIELD.to_owned()),
        ..TokenUsage::default()
    }
}

const FLASH: Vendor = Vendor {
    make: opencode_new,
    model: "deepseek-v4-flash",
};

async fn chat_usage(usage: &str) -> TokenUsage {
    let data = completion(r#"{"content":"ok"}"#, "stop", usage);
    parse(FLASH, &data).await.usage.unwrap()
}

async fn stream_usage(usage: &str) -> TokenUsage {
    let events = vec![
        event(r#"{"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#),
        event(&format!(r#"{{"choices":[],"usage":{usage}}}"#)),
    ];
    streamed(FLASH, events).await.0.usage.unwrap()
}

#[test]
fn opencode_chat_reads_deepseek_cache_hits() {
    run(|| async {
        let usage = chat_usage(&deep_seek_usage(1408, 112)).await;
        assert_eq!(usage, expected_usage(1408.0));
    });
}

#[test]
fn opencode_stream_reads_deepseek_cache_hits() {
    run(|| async {
        let usage = stream_usage(&deep_seek_usage(1408, 112)).await;
        assert_eq!(usage, expected_usage(1408.0));
    });
}

/// `promptCacheUsage(usage)`.
fn assert_prompt_cache(usage: Option<&str>, expected: Option<(f64, &str)>) {
    let value = usage.map(parsed);
    let mut into = TokenUsage::default();
    prompt_cache_usage(value.as_ref(), &mut into);
    assert_cache(&into, expected);
}

#[test]
fn prompt_cache_usage_with_both_fields() {
    let both = "prompt_tokens_details.cached_tokens+prompt_cache_hit_tokens";
    assert_prompt_cache(
        Some(r#"{"prompt_tokens_details":{"cached_tokens":0},"prompt_cache_hit_tokens":1408}"#),
        Some((1408.0, both)),
    );
    assert_prompt_cache(
        Some(r#"{"prompt_tokens_details":{"cached_tokens":900},"prompt_cache_hit_tokens":1408}"#),
        Some((900.0, both)),
    );
    assert_prompt_cache(
        Some(r#"{"prompt_tokens_details":{"cached_tokens":900}}"#),
        Some((900.0, OPENAI_FIELD)),
    );
    assert_prompt_cache(Some("{}"), None);
    assert_prompt_cache(None, None);
}

#[test]
fn prompt_cache_usage_keeps_zero() {
    assert_prompt_cache(
        Some(r#"{"prompt_cache_hit_tokens":0}"#),
        Some((0.0, DEEPSEEK_FIELD)),
    );
    assert_prompt_cache(
        Some(r#"{"prompt_tokens_details":{"cached_tokens":0}}"#),
        Some((0.0, OPENAI_FIELD)),
    );
    assert_prompt_cache(Some(r#"{"prompt_tokens_details":{}}"#), None);
    assert_prompt_cache(Some(r#"{"prompt_cache_hit_tokens":null}"#), None);
}

#[test]
fn opencode_miss_reaches_usage_as_zero() {
    run(|| async {
        let miss = deep_seek_usage(0, 1520);
        assert_eq!(chat_usage(&miss).await, expected_usage(0.0));
        assert_eq!(stream_usage(&miss).await, expected_usage(0.0));
    });
}

// ─── openrouter.test.ts ──────────────────────────────────────────────────────

#[test]
fn openrouter_name_and_capabilities() {
    run(|| async {
        let (name, capabilities) = OPENROUTER.idle();
        assert_eq!(name, "OpenRouter");
        assert_eq!(capabilities.max_tokens, 8192.0);
        assert!(capabilities.streaming);
        assert!(capabilities.tool_calling);
        assert!(capabilities.vision);
        assert!(capabilities.system_prompt);
        assert_eq!(capabilities.context_window, Some(128_000.0));
    });
}

/// `internals.model` and `internals.baseUrl`: the model and URL of one `chat`.
async fn openrouter_sends(model: &str, base: &str) {
    let server = Server::new(vec![ok_reply()]);
    let recorded = Recorded::over(&server);
    openrouter::new("test-key", model, base, deps_with(recorded.clone()))
        .unwrap()
        .chat(&"sys".into(), vec![user("hi")], Vec::new(), None)
        .await
        .unwrap();
    assert_eq!(
        recorded.calls.borrow()[0].0,
        format!("{base}/chat/completions")
    );
    assert_eq!(string(&server.bodies()[0], "model").unwrap(), model);
}

#[test]
fn openrouter_default_model_and_base_url() {
    run(|| async { openrouter_sends(OPENROUTER.model, OPENROUTER_URL).await });
}

#[test]
fn openrouter_custom_model_and_base_url() {
    run(|| async {
        openrouter_sends(
            "anthropic/claude-sonnet-4",
            "https://custom.openrouter.ai/v1",
        )
        .await;
    });
}

#[test]
fn openrouter_ranking_headers() {
    run(|| async {
        let server = Server::new(vec![ok_reply()]);
        let request = headers_of(&OPENROUTER.on(&server), &server).await;
        assert_eq!(
            header(&request, "HTTP-Referer").unwrap(),
            "https://github.com/okandemirel/Strada.Brain"
        );
        assert_eq!(header(&request, "X-Title").unwrap(), "Strada.Brain");
        assert_eq!(
            header(&request, "Authorization").unwrap(),
            "Bearer test-key"
        );
    });
}

// ─── together.test.ts ────────────────────────────────────────────────────────

#[test]
fn together_name_and_capabilities() {
    run(|| async {
        let (name, capabilities) = TOGETHER.idle();
        assert_eq!(name, "Together AI");
        assert_eq!(capabilities.max_tokens, 4096.0);
        assert!(!capabilities.vision);
        assert!(capabilities.tool_calling);
    });
}

#[test]
fn together_uses_api_total_tokens() {
    run(|| async {
        let usage = r#"{"prompt_tokens":10,"completion_tokens":5,"total_tokens":18}"#;
        total(TOGETHER, "Hello from Together", usage, 18.0).await;
    });
}

#[test]
fn together_calculates_total() {
    run(|| async { total(TOGETHER, "test", USAGE, 15.0).await });
}

#[test]
fn together_parses_tool_calls() {
    run(|| async { one_tool_call(TOGETHER, "code_search", r#""{\"query\":\"test\"}""#).await });
}
