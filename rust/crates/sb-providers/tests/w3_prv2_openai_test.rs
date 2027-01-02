//! Ports of `openai.test.ts`, `provider-features.test.ts`, `reasoning-effort.test.ts`,
//! `reasoning-effort-correction.test.ts`, `structured-output.test.ts`,
//! `token-usage-contract.test.ts` and `call-options-contract.test.ts` of `src/agents/providers/`.
//! The `fetch` they stub is a stub here too: it keeps what each call was given and answers from
//! memory, so hosts, headers and signals are the ones the providers passed.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use common::{Sync, isolated, jwt};
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallHooks, ProviderCallOptions, ResponseSchema,
};
use sb_contracts::common::fetch_with_retry::BackoffInfo;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_log::runtime_paths::Env;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::claude::{ClaudeAuth, ClaudeProvider};
use sb_providers::agents::providers::claude_model_catalog::CLAUDE_NONSTREAMING_MAX_TOKENS;
use sb_providers::agents::providers::fallback_chain::{
    FallbackChainOptions, FallbackChainProvider,
};
use sb_providers::agents::providers::http::Http;
use sb_providers::agents::providers::ollama::OllamaProvider;
use sb_providers::agents::providers::openai::{
    ChatGptSubscriptionAuth, OpenAiProvider, OpenAiProviderAuth, ProviderDeps,
};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::{
    deepseek, fireworks, gemini, groq, kimi, minimax, mistral, opencode, openrouter, qwen, together,
};
use sb_providers::common::cli_process::SyncResult;
use sb_rt::{AbortController, AbortReason, AbortSignal, Task};

// ─── the stubbed `fetch` ─────────────────────────────────────────────────────

#[derive(Clone)]
struct Canned {
    status: f64,
    headers: Vec<(&'static str, &'static str)>,
    /// `None`: `body: null`.
    body: Option<String>,
}

fn reply(status: u16, body: &str) -> Canned {
    Canned {
        status: f64::from(status),
        headers: Vec::new(),
        body: Some(body.to_owned()),
    }
}

fn ok(body: &str) -> Canned {
    reply(200, body)
}

impl Canned {
    fn header(mut self, name: &'static str, value: &'static str) -> Self {
        self.headers.push((name, value));
        self
    }
}

struct Call {
    url: String,
    method: String,
    headers: Vec<(String, String)>,
    body: String,
    signal: Option<AbortSignal>,
    /// Body reads made before this call.
    reads_before: usize,
}

impl Call {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn json(&self) -> Value {
        json::parse(&self.body).unwrap()
    }
}

/// What happened to the response bodies.
#[derive(Default)]
struct Seen {
    reads: Cell<usize>,
    cancels: Cell<usize>,
}

struct Chunks {
    left: RefCell<VecDeque<Vec<u8>>>,
    seen: Rc<Seen>,
}

fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

impl BodyStream for Chunks {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        self.seen.reads.set(self.seen.reads.get() + 1);
        settled(Ok(self.left.borrow_mut().pop_front()))
    }
    fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.seen.cancels.set(self.seen.cancels.get() + 1);
        self.left.borrow_mut().clear();
        settled(Ok(()))
    }
}

type Answer = Box<dyn Fn(usize, &Call) -> Canned>;

struct Stub {
    answer: RefCell<Answer>,
    calls: RefCell<Vec<Call>>,
    seen: Rc<Seen>,
}

impl Stub {
    fn answering(answer: impl Fn(usize, &Call) -> Canned + 'static) -> Rc<Self> {
        Rc::new(Self {
            answer: RefCell::new(Box::new(answer)),
            calls: RefCell::default(),
            seen: Rc::default(),
        })
    }

    /// The replies in order, the last one again after that.
    fn replies(replies: Vec<Canned>) -> Rc<Self> {
        Self::answering(move |n, _| replies[n.min(replies.len() - 1)].clone())
    }

    fn one(reply: Canned) -> Rc<Self> {
        Self::replies(vec![reply])
    }

    fn count(&self) -> usize {
        self.calls.borrow().len()
    }

    fn body(&self, call: usize) -> Value {
        self.calls.borrow()[call].json()
    }

    fn url(&self, call: usize) -> String {
        self.calls.borrow()[call].url.clone()
    }

    fn header(&self, call: usize, name: &str) -> Option<String> {
        self.calls.borrow()[call].header(name).map(str::to_owned)
    }
}

impl Fetch for Stub {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let body = match &init.body {
            Some(sb_security::security::browser_security::FetchBody::Text(text)) => text.clone(),
            _ => String::new(),
        };
        let call = Call {
            url: url.to_owned(),
            method: init.method.clone().unwrap_or_else(|| "GET".to_owned()),
            headers: init.headers.clone(),
            body,
            signal: init.signal,
            reads_before: self.seen.reads.get(),
        };
        let n = self.count();
        let canned = (self.answer.borrow())(n, &call);
        self.calls.borrow_mut().push(call);
        let mut headers = Headers::new();
        for (name, value) in canned.headers {
            headers.push(name, value);
        }
        let stream = canned.body.map(|body| {
            let left = if body.is_empty() {
                VecDeque::new()
            } else {
                VecDeque::from([body.into_bytes()])
            };
            Rc::new(Chunks {
                left: RefCell::new(left),
                seen: self.seen.clone(),
            }) as Rc<dyn BodyStream>
        });
        settled(Ok(Response::new(canned.status, headers, stream)))
    }
}

// ─── runtime and providers ───────────────────────────────────────────────────

/// The logger of the process, and a runtime with a clock that needs no waiting.
fn run<F: Future<Output = ()>>(test: impl FnOnce() -> F + Send + 'static) {
    static LOG: std::sync::OnceLock<sb_replay::TempDir> = std::sync::OnceLock::new();
    let dir = LOG.get_or_init(|| sb_replay::TempDir::new().unwrap());
    sb_log::create_logger("debug", &dir.join("test.log")).unwrap();
    isolated(test);
}

fn env_of(pairs: &[(&str, &str)]) -> Env {
    [
        ("HOME", "/nonexistent-w3-prv2"),
        ("CODEX_HOME", "/nonexistent-w3-prv2"),
    ]
    .iter()
    .chain(pairs)
    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
    .collect()
}

fn deps_env(stub: &Rc<Stub>, env: &[(&str, &str)]) -> ProviderDeps {
    ProviderDeps {
        http: stub.clone(),
        env: env_of(env).into(),
        spawn_sync: Rc::new(Sync::returning(SyncResult {
            status: Some(0),
            stdout: Some("codex-cli 0.150.0\n".to_owned()),
            ..SyncResult::default()
        })),
    }
}

fn deps(stub: &Rc<Stub>) -> ProviderDeps {
    deps_env(stub, &[])
}

/// The key of the original, put together so that no scanner takes it for a key.
fn test_key() -> String {
    ["sk-", "test"].concat()
}

const OPENAI_URL: &str = "https://api.openai.com/v1";
const COMPAT_URL: &str = "https://compat.example.test/v1";

fn openai_at(
    auth: impl Into<OpenAiProviderAuth>,
    model: &str,
    base: &str,
    d: ProviderDeps,
) -> OpenAiProvider {
    OpenAiProvider::new(auth, model, base, "OpenAI", d).unwrap()
}

/// `new OpenAIProvider(key)`.
fn openai(stub: &Rc<Stub>) -> OpenAiProvider {
    openai_at(test_key().as_str(), "gpt-5.2", OPENAI_URL, deps(stub))
}

fn auth(access_token: &str, account_id: &str) -> ChatGptSubscriptionAuth {
    ChatGptSubscriptionAuth {
        access_token: Some(access_token.to_owned()),
        account_id: Some(account_id.to_owned()),
        ..ChatGptSubscriptionAuth::default()
    }
}

fn subscribed(auth: ChatGptSubscriptionAuth, model: &str, d: ProviderDeps) -> OpenAiProvider {
    openai_at(
        OpenAiProviderAuth::ChatGptSubscription(auth),
        model,
        OPENAI_URL,
        d,
    )
}

fn subscription(stub: &Rc<Stub>) -> OpenAiProvider {
    subscribed(auth("access-token", "account-id"), "gpt-5.2", deps(stub))
}

/// `new <Class>(key)`, with the constructor's default model and base URL of the original.
fn vendor(name: &str, key: &str, stub: &Rc<Stub>) -> OpenAiProvider {
    let d = deps(stub);
    match name {
        "OpenAI" => OpenAiProvider::new(key, "gpt-5.2", OPENAI_URL, "OpenAI", d),
        "DeepSeek" => deepseek::new(key, "deepseek-chat", "https://api.deepseek.com/v1", d),
        "Gemini" => gemini::new(
            key,
            "gemini-3-flash-preview",
            "https://generativelanguage.googleapis.com/v1beta/openai",
            d,
        ),
        "Groq" => groq::new(
            key,
            "openai/gpt-oss-120b",
            "https://api.groq.com/openai/v1",
            d,
        ),
        "Mistral" => mistral::new(key, "mistral-large-latest", "https://api.mistral.ai/v1", d),
        "Kimi" => kimi::new(key, "kimi-for-coding", "https://api.kimi.com/coding/v1", d),
        "Qwen" => qwen::new(
            key,
            "qwen-max",
            "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
            d,
        ),
        "MiniMax" => minimax::new(key, "MiniMax-M2.7", "https://api.minimax.io/v1", d),
        "Together" => together::new(
            key,
            "meta-llama/Llama-4-Maverick-17B-128E-Instruct-FP8",
            "https://api.together.xyz/v1",
            d,
        ),
        "Fireworks" => fireworks::new(
            key,
            "accounts/fireworks/models/llama4-maverick-instruct-basic",
            "https://api.fireworks.ai/inference/v1",
            d,
        ),
        "OpenRouter" => openrouter::new(key, "openai/gpt-5.2", "https://openrouter.ai/api/v1", d),
        "OpenCode" => opencode::new(
            key,
            "qwen3.6-plus",
            opencode::OPENCODE_ZEN_BASE_URL,
            "OpenCode (Zen/Go)",
            d,
        ),
        other => panic!("vendor {other}"),
    }
    .unwrap()
}

fn claude(key: &str, stub: &Rc<Stub>) -> ClaudeProvider {
    let http: Http = stub.clone();
    ClaudeProvider::new(ClaudeAuth::ApiKey(key.to_owned()), None, http, &env_of(&[]))
}

fn ollama(stub: &Rc<Stub>) -> OllamaProvider {
    let http: Http = stub.clone();
    OllamaProvider::new("llama3.3", "http://localhost:11434", http)
}

// ─── messages, calls, values ─────────────────────────────────────────────────

fn user(text: &str) -> ConversationMessage {
    ConversationMessage::User(UserMessage {
        content: UserContent::Text(text.into()),
    })
}

fn tool_result(id: &str, content: &str) -> ConversationMessage {
    ConversationMessage::User(UserMessage {
        content: UserContent::Blocks(vec![MessageContent::ToolResult {
            tool_use_id: id.into(),
            content: content.into(),
            is_error: None,
        }]),
    })
}

fn assistant(content: &str, calls: Option<Vec<ToolCall>>) -> ConversationMessage {
    ConversationMessage::Assistant(AssistantMessage {
        content: content.into(),
        tool_calls: calls,
        stop_reason: None,
    })
}

fn call_of(id: &str, name: &str, input: &str, metadata: Option<&str>) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: name.to_owned(),
        input: value(input).as_object().unwrap().clone().into(),
        provider_metadata: metadata.map(|m| value(m).as_object().unwrap().clone()),
    }
}

type Reply = Result<ProviderResponse, sb_contracts::AppError>;

async fn chat_with(
    p: &impl IAIProvider,
    messages: Vec<ConversationMessage>,
    tools: Vec<ToolDefinition>,
    options: Option<ProviderCallOptions>,
) -> Reply {
    p.chat(&"system".into(), messages, tools, options).await
}

async fn chat(p: &impl IAIProvider, text: &str) -> Reply {
    chat_with(p, vec![user(text)], Vec::new(), None).await
}

/// `chatStream`, and the chunks it gave.
async fn stream(
    p: &impl IStreamingProvider,
    options: Option<ProviderCallOptions>,
) -> (Reply, Vec<String>) {
    let chunks = Rc::new(RefCell::new(Vec::new()));
    let kept = chunks.clone();
    let on_chunk: StreamCallback = Rc::new(move |c: JsString| {
        kept.borrow_mut().push(c.to_string_lossy());
    });
    let reply = p
        .chat_stream(
            &"system".into(),
            vec![user("ping")],
            Vec::new(),
            on_chunk,
            options,
        )
        .await;
    (reply, chunks.take())
}

fn capped(n: f64) -> Option<ProviderCallOptions> {
    Some(ProviderCallOptions {
        max_tokens: Some(n),
        ..ProviderCallOptions::default()
    })
}

fn signalled(signal: AbortSignal) -> Option<ProviderCallOptions> {
    Some(ProviderCallOptions {
        signal: Some(signal),
        ..ProviderCallOptions::default()
    })
}

fn value(text: &str) -> Value {
    json::parse(text).unwrap()
}

/// Keys sorted, as `toEqual` takes no notice of their order.
fn normal(v: &Value) -> Value {
    match v {
        Value::Array(items) => Value::Array(items.iter().map(normal).collect()),
        Value::Object(o) => {
            let mut kept: Vec<(JsString, Value)> =
                o.iter().map(|(k, v)| (k.clone(), normal(v))).collect();
            kept.sort_by(|a, b| a.0.units().cmp(b.0.units()));
            Value::Object(kept.into_iter().collect())
        }
        _ => v.clone(),
    }
}

#[track_caller]
fn assert_json(actual: &Value, expected: &str) {
    assert_eq!(normal(actual), normal(&value(expected)));
}

/// A member by a dotted path; a number is an index.
fn at<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(v, |v, key| match v {
        Value::Array(items) => items.get(key.parse::<usize>().ok()?),
        _ => v.get(key),
    })
}

fn number(v: &Value, path: &str) -> Option<f64> {
    at(v, path).and_then(Value::as_number)
}

fn string(v: &Value, path: &str) -> Option<String> {
    at(v, path)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

fn list<'a>(v: &'a Value, path: &str) -> &'a [Value] {
    match at(v, path) {
        Some(Value::Array(items)) => items,
        other => panic!("{path}: {other:?}"),
    }
}

fn assistant_wire(body: &Value) -> Value {
    list(body, "messages")
        .iter()
        .find(|m| string(m, "role").as_deref() == Some("assistant"))
        .unwrap()
        .clone()
}

fn text_of(reply: &ProviderResponse) -> String {
    reply.text.to_string_lossy()
}

fn used(input: f64, output: f64, total: f64) -> TokenUsage {
    TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: total,
        ..TokenUsage::default()
    }
}

#[track_caller]
fn assert_matches(text: &str, pattern: &str, flags: &str) {
    let mut re = sb_js::Regex::new(pattern, flags).unwrap();
    assert!(re.test(text).unwrap(), "{text} !~ /{pattern}/{flags}");
}

#[track_caller]
fn assert_no_match(text: &str, pattern: &str, flags: &str) {
    let mut re = sb_js::Regex::new(pattern, flags).unwrap();
    assert!(!re.test(text).unwrap(), "{text} =~ /{pattern}/{flags}");
}

/// A chat-completions reply.
fn completion(content: &str, finish: &str, input: u32, output: u32) -> Canned {
    ok(&format!(
        r#"{{"choices":[{{"message":{{"content":"{content}","tool_calls":[]}},"finish_reason":"{finish}"}}],"usage":{{"prompt_tokens":{input},"completion_tokens":{output}}}}}"#
    ))
}

fn plain() -> Canned {
    completion("ok", "stop", 1, 1)
}

fn tool_reply(arguments: &str) -> Canned {
    let arguments = json::stringify(&Value::from(arguments)).unwrap();
    ok(&format!(
        r#"{{"choices":[{{"message":{{"content":null,"tool_calls":[{{"id":"call_abc","type":"function","function":{{"name":"file_read","arguments":{arguments}}}}}]}},"finish_reason":"tool_calls"}}],"usage":{{"prompt_tokens":50,"completion_tokens":30}}}}"#
    ))
}

fn file_read_tool() -> ToolDefinition {
    ToolDefinition {
        name: "file_read".to_owned(),
        description: "Read a file".to_owned(),
        input_schema: value(r#"{"type":"object"}"#).as_object().unwrap().clone(),
    }
}

/// Server-sent events, the lines joined by a newline.
fn sse(lines: &[&str]) -> Canned {
    ok(&lines.join("\n")).header("content-type", "text/event-stream")
}

/// A subscription stream that completes with `text`.
fn completed(text: &str, usage: &str) -> Canned {
    let data = format!(
        r#"data: {{"response":{{"usage":{usage},"output":[{{"id":"m","type":"message","role":"assistant","content":[{{"type":"output_text","text":"{text}"}}]}}]}}}}"#
    );
    sse(&["event: response.completed", &data, ""])
}

const ONE_ONE: &str = r#"{"input_tokens":1,"output_tokens":1,"total_tokens":2}"#;
const RESPONSES_URL: &str = "https://chatgpt.com/backend-api/codex/responses";

// ═══ openai.test.ts ══════════════════════════════════════════════════════════

#[test]
fn parses_a_simple_text_response_correctly() {
    run(|| async {
        let stub = Stub::one(completion("Hi", "stop", 10, 20));
        let result = chat(&openai(&stub), "Hello").await.unwrap();
        assert_eq!(text_of(&result), "Hi");
        assert!(result.tool_calls.is_empty());
        assert_eq!(result.stop_reason, StopReason::EndTurn);
        assert_eq!(result.usage, Some(used(10.0, 20.0, 30.0)));
    });
}

#[test]
fn parses_tool_call_response_with_json_arguments() {
    run(|| async {
        let stub = Stub::one(tool_reply(r#"{"path":"Assets/test.cs"}"#));
        let result = chat_with(
            &openai(&stub),
            vec![user("Read file")],
            vec![file_read_tool()],
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            result.tool_calls,
            vec![call_of(
                "call_abc",
                "file_read",
                r#"{"path":"Assets/test.cs"}"#,
                None
            )]
        );
        assert_eq!(result.stop_reason, StopReason::ToolUse);
    });
}

#[test]
fn falls_back_to_raw_arguments_when_json_arguments_are_malformed() {
    run(|| async {
        let stub = Stub::one(tool_reply("not valid json {{{"));
        let result = chat_with(
            &openai(&stub),
            vec![user("Read file")],
            vec![file_read_tool()],
            None,
        )
        .await
        .unwrap();
        assert_eq!(result.tool_calls.len(), 1);
        assert_json(
            &result.tool_calls[0].input.clone(),
            r#"{"_rawArguments":"not valid json {{{"}"#,
        );
    });
}

#[test]
fn throws_an_error_with_the_status_code_on_non_retryable_api_failure() {
    run(|| async {
        let stub = Stub::one(reply(400, "Bad Request"));
        let error = chat(&openai(&stub), "Hi").await.unwrap_err();
        assert!(
            error.message.contains("OpenAI API error 400"),
            "{}",
            error.message
        );
    });
}

#[test]
fn retries_on_429_and_eventually_throws_after_max_retries() {
    run(|| async {
        let stub = Stub::one(reply(429, "Rate limit exceeded").header("retry-after", "0"));
        let error = chat(&openai(&stub), "Hi").await.unwrap_err();
        assert!(
            error.message.contains("OpenAI rate-limited (HTTP 429)"),
            "{}",
            error.message
        );
        assert_eq!(stub.count(), 4);
    });
}

#[test]
fn maps_stop_reasons() {
    run(|| async {
        for (finish, expected) in [
            ("tool_calls", StopReason::ToolUse),
            ("length", StopReason::MaxTokens),
            ("stop", StopReason::EndTurn),
        ] {
            let stub = Stub::one(completion("test", finish, 10, 10));
            let result = chat(&openai(&stub), "x").await.unwrap();
            assert_eq!(result.stop_reason, expected, "{finish}");
        }
    });
}

#[test]
fn a_per_call_max_tokens_caps_the_request_below_the_configured_maximum() {
    run(|| async {
        let stub = Stub::one(completion("Hi", "stop", 10, 20));
        let provider = openai(&stub);
        let configured = provider.capabilities().max_tokens;
        for options in [
            capped((configured / 2.0).floor()),
            capped(configured * 10.0),
            None,
        ] {
            chat_with(&provider, vec![user("Hello")], Vec::new(), options)
                .await
                .unwrap();
        }
        let sent = |n| number(&stub.body(n), "max_completion_tokens");
        assert_eq!(sent(0), Some((configured / 2.0).floor()));
        assert_eq!(sent(1), Some(configured));
        assert_eq!(sent(2), Some(configured));
    });
}

#[test]
fn sends_max_completion_tokens_never_max_tokens_to_the_official_endpoint() {
    run(|| async {
        let stub = Stub::one(completion("Hi", "stop", 1, 1));
        let provider = openai(&stub);
        chat(&provider, "Hi").await.unwrap();
        // The original takes whatever the stream makes of a JSON reply.
        let _ = stream(&provider, None).await;
        assert_eq!(stub.count(), 2);
        for n in [0, 1] {
            let body = stub.body(n);
            assert_eq!(
                number(&body, "max_completion_tokens"),
                Some(provider.capabilities().max_tokens)
            );
            assert!(body.get("max_tokens").is_none());
        }
    });
}

#[test]
fn gives_a_reasoning_model_on_the_official_endpoint_room_to_reason() {
    run(|| async {
        let stub = Stub::one(completion("Hi", "stop", 1, 1));
        let cap = |model: &str, base: &str| {
            openai_at(test_key().as_str(), model, base, deps(&stub))
                .capabilities()
                .max_tokens
        };
        let reasoning = openai_at(test_key().as_str(), "gpt-5.2", OPENAI_URL, deps(&stub));
        assert_eq!(reasoning.capabilities().max_tokens, 32_768.0);
        chat(&reasoning, "Hi").await.unwrap();
        assert_eq!(
            number(&stub.body(0), "max_completion_tokens"),
            Some(32_768.0)
        );
        assert_eq!(cap("o4-mini", OPENAI_URL), 32_768.0);
        assert_eq!(cap("gpt-4o", OPENAI_URL), 4096.0);
        assert_eq!(cap("gpt-5.2", COMPAT_URL), 4096.0);
        assert_eq!(
            subscribed(auth("t", "a"), "gpt-5.2", deps(&stub))
                .capabilities()
                .max_tokens,
            4096.0
        );
    });
}

#[test]
fn keeps_max_tokens_for_an_openai_compatible_endpoint() {
    run(|| async {
        let stub = Stub::one(completion("Hi", "stop", 1, 1));
        let provider = openai_at(test_key().as_str(), "some-model", COMPAT_URL, deps(&stub));
        chat(&provider, "Hi").await.unwrap();
        assert!(stub.body(0).get("max_tokens").is_some());
        assert!(stub.body(0).get("max_completion_tokens").is_none());
    });
}

#[test]
fn switches_once_when_a_compatible_endpoint_names_max_completion_tokens() {
    run(|| async {
        let refusal = r#"{"error":{"message":"Unsupported parameter: 'max_tokens' is not supported with this model. Use 'max_completion_tokens' instead.","type":"invalid_request_error","param":"max_tokens","code":"unsupported_parameter"}}"#;
        let stub = Stub::replies(vec![reply(400, refusal), completion("Hi", "stop", 1, 1)]);
        let provider = openai_at(
            test_key().as_str(),
            "o4-mini",
            "https://my-resource.openai.azure.example/openai/v1",
            deps(&stub),
        );
        assert_eq!(text_of(&chat(&provider, "Hi").await.unwrap()), "Hi");
        assert!(stub.body(0).get("max_tokens").is_some());
        assert!(stub.body(1).get("max_completion_tokens").is_some());
        assert!(stub.body(1).get("max_tokens").is_none());
        chat(&provider, "Hi").await.unwrap();
        assert_eq!(stub.count(), 3);
        assert!(stub.body(2).get("max_completion_tokens").is_some());
    });
}

#[test]
fn does_not_include_tools_in_the_request_body_when_tools_array_is_empty() {
    run(|| async {
        let stub = Stub::one(completion("Hi", "stop", 10, 20));
        chat(&openai(&stub), "Hello").await.unwrap();
        assert!(stub.body(0).get("tools").is_none());
    });
}

#[test]
fn supports_chatgpt_codex_subscription_auth_for_streaming_responses() {
    run(|| async {
        let stub = Stub::one(sse(&[
            "event: response.output_text.delta",
            r#"data: {"delta":"pong"}"#,
            "",
            "event: response.completed",
            r#"data: {"response":{"usage":{"input_tokens":3,"output_tokens":1,"total_tokens":4},"output":[{"id":"msg_1","type":"message","role":"assistant","content":[{"type":"output_text","text":"pong"}]}]}}"#,
            "",
        ]));
        let result = chat(&subscription(&stub), "ping").await.unwrap();
        assert_eq!(stub.url(0), RESPONSES_URL);
        assert_eq!(stub.calls.borrow()[0].method, "POST");
        assert_eq!(
            stub.header(0, "Authorization").as_deref(),
            Some("Bearer access-token")
        );
        assert_eq!(
            stub.header(0, "ChatGPT-Account-Id").as_deref(),
            Some("account-id")
        );
        assert_json(
            at(&stub.body(0), "input").unwrap(),
            r#"[{"role":"user","content":[{"type":"input_text","text":"ping"}]}]"#,
        );
        assert_eq!(text_of(&result), "pong");
        assert!(result.tool_calls.is_empty());
        assert_eq!(result.stop_reason, StopReason::EndTurn);
        assert_eq!(result.usage, Some(used(3.0, 1.0, 4.0)));
    });
}

#[test]
fn treats_subscription_keepalive_heartbeats_as_stream_progress() {
    run(|| async {
        let stub = Stub::one(sse(&[
            "event: keepalive",
            r#"data: {"type":"keepalive","sequence_number":3}"#,
            "",
            "event: response.output_text.delta",
            r#"data: {"delta":"hi"}"#,
            "",
            "event: response.completed",
            r#"data: {"response":{"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2},"output":[{"id":"m","type":"message","role":"assistant","content":[{"type":"output_text","text":"hi"}]}]}}"#,
            "",
        ]));
        let (result, chunks) = stream(&subscription(&stub), None).await;
        assert!(chunks.contains(&String::new()));
        assert!(chunks.contains(&"hi".to_owned()));
        assert_eq!(text_of(&result.unwrap()), "hi");
    });
}

#[test]
fn requests_reasoning_summaries_and_treats_summary_deltas_as_progress() {
    run(|| async {
        let stub = Stub::one(sse(&[
            "event: response.reasoning_summary_text.delta",
            r#"data: {"delta":"thinking about it"}"#,
            "",
            "event: response.output_text.delta",
            r#"data: {"delta":"answer"}"#,
            "",
            "event: response.completed",
            r#"data: {"response":{"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2},"output":[{"id":"m","type":"message","role":"assistant","content":[{"type":"output_text","text":"answer"}]}]}}"#,
            "",
        ]));
        let (result, chunks) = stream(&subscription(&stub), None).await;
        let body = stub.body(0);
        assert_json(at(&body, "reasoning").unwrap(), r#"{"summary":"auto"}"#);
        assert!(at(&body, "reasoning.effort").is_none());
        assert!(chunks.contains(&String::new()));
        assert_eq!(text_of(&result.unwrap()), "answer");
    });
}

#[test]
fn treats_subscription_function_call_argument_streaming_as_stream_progress() {
    run(|| async {
        let stub = Stub::one(sse(&[
            "event: response.output_item.added",
            r#"data: {"item":{"id":"fc_1","type":"function_call","call_id":"call_1","name":"do_thing","arguments":""}}"#,
            "",
            "event: response.function_call_arguments.delta",
            r#"data: {"item_id":"fc_1","delta":"{\"x\":1}"}"#,
            "",
            "event: response.output_item.done",
            r#"data: {"item":{"id":"fc_1","type":"function_call","call_id":"call_1","name":"do_thing","arguments":"{\"x\":1}"}}"#,
            "",
            "event: response.completed",
            r#"data: {"response":{"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2},"output":[]}}"#,
            "",
        ]));
        let (result, chunks) = stream(&subscription(&stub), None).await;
        let result = result.unwrap();
        assert!(chunks.contains(&String::new()));
        assert_eq!(result.tool_calls.len(), 1);
        assert_eq!(result.tool_calls[0].name, "do_thing");
        assert_json(&result.tool_calls[0].input.clone(), r#"{"x":1}"#);
    });
}

#[test]
fn forwards_the_abort_signal_to_the_subscription_responses_fetch() {
    run(|| async {
        let stub = Stub::one(completed("ok", ONE_ONE));
        let ac = AbortController::new();
        let (result, _) = stream(&subscription(&stub), signalled(ac.signal().clone())).await;
        result.unwrap();
        assert_eq!(stub.url(0), RESPONSES_URL);
        // The signal fetch got is the caller's: aborting the caller's aborts it.
        let sent = stub.calls.borrow()[0].signal.clone().unwrap();
        assert!(!sent.aborted());
        ac.abort(AbortReason::Aborted);
        assert!(sent.aborted());
    });
}

#[test]
fn rejects_the_subscription_stream_when_the_abort_signal_is_already_aborted() {
    run(|| async {
        let stub = Stub::one(ok(""));
        let ac = AbortController::new();
        ac.abort(AbortReason::Aborted);
        let (result, _) = stream(&subscription(&stub), signalled(ac.signal().clone())).await;
        assert_matches(&result.unwrap_err().message, "aborted", "i");
    });
}

#[test]
fn uses_output_text_for_assistant_replay_on_the_subscription_responses_endpoint() {
    run(|| async {
        let stub = Stub::one(completed(
            "done",
            r#"{"input_tokens":3,"output_tokens":1,"total_tokens":4}"#,
        ));
        chat_with(
            &subscription(&stub),
            vec![
                user("start"),
                assistant(
                    "previous answer",
                    Some(vec![call_of("call_1", "probe", "{}", None)]),
                ),
                tool_result("call_1", r#"{"ok":true}"#),
            ],
            Vec::new(),
            None,
        )
        .await
        .unwrap();
        assert_json(
            at(&stub.body(0), "input").unwrap(),
            r#"[
              {"role":"user","content":[{"type":"input_text","text":"start"}]},
              {"role":"assistant","content":[{"type":"output_text","text":"previous answer"}]},
              {"type":"function_call","call_id":"call_1","name":"probe","arguments":"{}"},
              {"type":"function_call_output","call_id":"call_1","output":"{\"ok\":true}"}
            ]"#,
        );
    });
}

#[test]
fn performs_a_real_subscription_health_probe_against_the_responses_endpoint() {
    run(|| async {
        let stub = Stub::one(ok("unread"));
        let healthy = subscription(&stub).health_check().unwrap().await.unwrap();
        assert!(healthy);
        assert_eq!(stub.url(0), RESPONSES_URL);
        assert_eq!(stub.calls.borrow()[0].method, "POST");
        assert_eq!(
            stub.header(0, "Authorization").as_deref(),
            Some("Bearer access-token")
        );
        assert_eq!(
            stub.header(0, "ChatGPT-Account-Id").as_deref(),
            Some("account-id")
        );
        assert!(stub.calls.borrow()[0].signal.is_some());
        let body = stub.body(0);
        assert_eq!(string(&body, "model").as_deref(), Some("gpt-5.2"));
        assert_eq!(body.get("store"), Some(&Value::Bool(false)));
        assert_eq!(body.get("stream"), Some(&Value::Bool(true)));
        assert!(body.get("max_output_tokens").is_none());
        assert!(stub.seen.cancels.get() > 0);
    });
}

#[test]
fn fails_subscription_health_check_when_the_responses_endpoint_rejects_the_probe() {
    run(|| async {
        let stub = Stub::one(reply(401, "Unauthorized"));
        let provider = subscribed(auth("bad-token", "account-id"), "gpt-5.2", deps(&stub));
        assert!(!provider.health_check().unwrap().await.unwrap());
    });
}

#[test]
fn surfaces_a_model_rejection_reason_instead_of_a_sign_in_prompt() {
    run(|| async {
        let stub = Stub::one(reply(
            400,
            r#"{"detail":"The 'gpt-4.1-mini' model is not supported when using Codex with a ChatGPT account."}"#,
        ));
        let provider = subscribed(
            auth("valid-non-jwt-token", "account-id"),
            "gpt-4.1-mini",
            deps(&stub),
        );
        assert!(!provider.health_check().unwrap().await.unwrap());
        let detail = provider.get_last_health_detail().unwrap();
        assert!(detail.contains("gpt-4.1-mini"), "{detail}");
        assert_matches(&detail, "not supported|not accepted", "i");
        assert_no_match(&detail, "sign in again", "i");
    });
}

#[test]
fn fails_subscription_health_check_locally_when_the_token_is_already_expired() {
    run(|| async {
        let stub = Stub::one(ok(""));
        let provider = subscribed(auth(&jwt(-300, ""), "account-id"), "gpt-5.2", deps(&stub));
        assert!(!provider.health_check().unwrap().await.unwrap());
        assert_eq!(stub.count(), 0);
    });
}

/// `subscription listModels()`: a provider whose `auth.json` is in `dir`.
async fn cached_models(dir: &sb_replay::TempDir, stub: &Rc<Stub>) -> Vec<String> {
    let auth = ChatGptSubscriptionAuth {
        auth_file: Some(dir.join("auth.json")),
        ..auth("tok", "acct")
    };
    subscribed(auth, "gpt-5.4", deps(stub))
        .list_models()
        .unwrap()
        .await
        .unwrap()
}

#[test]
fn returns_the_slugs_from_the_sibling_models_cache() {
    run(|| async {
        let dir = sb_replay::TempDir::new().unwrap();
        std::fs::write(
            dir.join("models_cache.json"),
            r#"{"fetched_at":"now","models":[{"slug":"gpt-5.5","display_name":"GPT 5.5"},{"slug":"gpt-5.4","display_name":"GPT 5.4"},{"slug":"gpt-5.4-mini","display_name":"GPT 5.4 mini"},{"slug":"gpt-5.3-codex-spark"}]}"#,
        )
        .unwrap();
        let stub = Stub::one(ok(""));
        let models = cached_models(&dir, &stub).await;
        for slug in ["gpt-5.5", "gpt-5.4-mini", "gpt-5.3-codex-spark"] {
            assert!(models.iter().any(|m| m == slug), "{models:?}");
        }
        assert_eq!(models.iter().filter(|m| *m == "gpt-5.4").count(), 1);
        assert_eq!(stub.count(), 0);
    });
}

#[test]
fn falls_back_to_this_model_when_the_cache_file_is_missing() {
    run(|| async {
        let dir = sb_replay::TempDir::new().unwrap();
        let stub = Stub::one(ok(""));
        assert_eq!(cached_models(&dir, &stub).await, ["gpt-5.4"]);
    });
}

#[test]
fn falls_back_to_this_model_when_the_cache_file_is_unparseable() {
    run(|| async {
        let dir = sb_replay::TempDir::new().unwrap();
        std::fs::write(dir.join("models_cache.json"), "{ not json").unwrap();
        let stub = Stub::one(ok(""));
        assert_eq!(cached_models(&dir, &stub).await, ["gpt-5.4"]);
    });
}

fn delta_stream() -> Canned {
    sse(&[
        "event: response.output_text.delta",
        r#"data: {"delta":"ok"}"#,
        "",
        "event: response.completed",
        r#"data: {"response":{"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2},"output":[{"id":"m","type":"message","role":"assistant","content":[{"type":"output_text","text":"ok"}]}]}}"#,
        "",
    ])
}

#[test]
fn adds_originator_codex_user_agent_openai_beta_session_id_and_bearer_token() {
    run(|| async {
        let stub = Stub::one(delta_stream());
        chat(&subscription(&stub), "ping").await.unwrap();
        let header = |name| stub.header(0, name).unwrap();
        assert_eq!(header("originator"), "codex_cli_rs");
        assert_matches(&header("User-Agent"), r"^codex_cli_rs\/.+", "");
        assert_eq!(header("OpenAI-Beta"), "responses=experimental");
        assert_matches(
            &header("session_id"),
            "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
            "i",
        );
        assert_eq!(header("Authorization"), "Bearer access-token");
        assert_eq!(header("ChatGPT-Account-Id"), "account-id");
        assert_eq!(header("chatgpt-account-id"), "account-id");
    });
}

#[test]
fn keeps_session_id_stable_across_turns_and_distinct_across_instances() {
    run(|| async {
        let stub = Stub::one(delta_stream());
        let provider = subscription(&stub);
        chat(&provider, "one").await.unwrap();
        chat(&provider, "two").await.unwrap();
        chat(&subscription(&stub), "ping").await.unwrap();
        let session = |n| stub.header(n, "session_id").unwrap();
        assert_eq!(session(1), session(0));
        assert_ne!(session(2), session(0));
    });
}

#[test]
fn does_not_leak_codex_identity_headers_into_api_key_mode() {
    run(|| async {
        let stub = Stub::one(completion("Hi", "stop", 1, 1));
        chat(&openai(&stub), "Hello").await.unwrap();
        assert!(stub.url(0).contains("api.openai.com"));
        assert_eq!(
            stub.header(0, "Authorization"),
            Some(format!("Bearer {}", test_key()))
        );
        for name in [
            "originator",
            "User-Agent",
            "OpenAI-Beta",
            "session_id",
            "ChatGPT-Account-Id",
        ] {
            assert_eq!(stub.header(0, name), None, "{name}");
        }
    });
}

/// The model one subscription call sends when `OPENAI_MODEL` is `gpt-5.4`.
async fn pinned_model(model: &str, account_listed: Option<bool>) -> Option<String> {
    let stub = Stub::one(delta_stream());
    let auth = ChatGptSubscriptionAuth {
        account_listed_model: account_listed,
        ..auth("access-token", "account-id")
    };
    let provider = subscribed(auth, model, deps_env(&stub, &[("OPENAI_MODEL", "gpt-5.4")]));
    chat(&provider, "ping").await.unwrap();
    string(&stub.body(stub.count() - 1), "model")
}

#[test]
fn sends_the_configured_openai_model_ignoring_a_churned_override() {
    run(|| async {
        assert_eq!(
            pinned_model("gpt-5.2", None).await.as_deref(),
            Some("gpt-5.4")
        );
    });
}

#[test]
fn sends_the_constructor_model_when_the_chooser_picked_it_from_the_accounts_list() {
    run(|| async {
        assert_eq!(
            pinned_model("gpt-5.6", Some(true)).await.as_deref(),
            Some("gpt-5.6")
        );
    });
}

#[test]
fn does_not_clamp_the_model_in_api_key_mode() {
    run(|| async {
        let stub = Stub::one(completion("Hi", "stop", 1, 1));
        let provider = openai_at(
            test_key().as_str(),
            "gpt-5.2",
            OPENAI_URL,
            deps_env(&stub, &[("OPENAI_MODEL", "gpt-5.4")]),
        );
        chat(&provider, "Hello").await.unwrap();
        assert!(stub.url(0).contains("chat/completions"));
        assert_eq!(string(&stub.body(0), "model").as_deref(), Some("gpt-5.2"));
    });
}

#[test]
fn surfaces_a_clear_message_on_a_400_model_unsupported_and_does_not_loop() {
    run(|| async {
        let stub = Stub::one(reply(
            400,
            r#"{"detail":"The 'gpt-5.2' model is not supported when using Codex with a ChatGPT account."}"#,
        ));
        let provider = subscription(&stub);
        let first = chat(&provider, "ping").await.unwrap_err();
        assert_matches(
            &first.message,
            r"not accepted by the ChatGPT\/Codex subscription endpoint",
            "i",
        );
        assert_eq!(stub.count(), 1);
        if let Err(error) = chat(&provider, "ping").await {
            assert_matches(&error.message, r"gpt-5\.4", "");
            assert_matches(&error.message, "API-key mode", "i");
            assert_no_match(&error.message, "sign in again", "i");
        }
    });
}

async fn ask(provider: &OpenAiProvider) -> Reply {
    stream(provider, None).await.0
}

fn a_subscription(stub: &Rc<Stub>) -> OpenAiProvider {
    subscribed(auth("t", "a"), "gpt-5.2", deps(stub))
}

#[test]
fn rejects_a_subscription_stream_that_ends_in_response_failed() {
    run(|| async {
        let stub = Stub::one(sse(&[
            "event: response.output_text.delta",
            r#"data: {"delta":"partial"}"#,
            "",
            "event: response.failed",
            r#"data: {"response":{"status":"failed","error":{"code":"context_length_exceeded","message":"Your input exceeds the context window of this model."}}}"#,
            "",
        ]));
        let error = ask(&a_subscription(&stub)).await.unwrap_err();
        assert_matches(
            &error.message,
            "stream failed: context_length_exceeded",
            "u",
        );
    });
}

#[test]
fn rejects_a_subscription_stream_that_carries_a_top_level_error_event() {
    run(|| async {
        let stub = Stub::one(sse(&[
            "event: error",
            r#"data: {"type":"error","code":"server_error","message":"The server had an error"}"#,
            "",
        ]));
        let error = ask(&a_subscription(&stub)).await.unwrap_err();
        assert_matches(&error.message, "stream failed: server_error", "u");
    });
}

#[test]
fn reports_response_incomplete_at_max_output_tokens_as_truncated_with_its_usage() {
    run(|| async {
        let stub = Stub::one(sse(&[
            "event: response.output_text.delta",
            r#"data: {"delta":"half an ans"}"#,
            "",
            "event: response.incomplete",
            r#"data: {"response":{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"usage":{"input_tokens":7,"output_tokens":9,"total_tokens":16},"output":[]}}"#,
            "",
        ]));
        let result = ask(&a_subscription(&stub)).await.unwrap();
        assert_eq!(text_of(&result), "half an ans");
        assert_eq!(result.stop_reason, StopReason::MaxTokens);
        let usage = result.usage.unwrap();
        assert_eq!(
            (usage.input_tokens, usage.output_tokens, usage.total_tokens),
            (7.0, 9.0, 16.0)
        );
    });
}

#[test]
fn keeps_a_cached_share_the_subscription_stream_reports_as_0() {
    run(|| async {
        let stub = Stub::replies(vec![
            completed(
                "ok",
                r#"{"input_tokens":7,"output_tokens":1,"total_tokens":8,"input_tokens_details":{"cached_tokens":0}}"#,
            ),
            completed(
                "ok",
                r#"{"input_tokens":7,"output_tokens":1,"total_tokens":8}"#,
            ),
        ]);
        let first = ask(&a_subscription(&stub)).await.unwrap();
        assert_eq!(
            first.usage,
            Some(TokenUsage {
                cache_read_input_tokens: Some(0.0),
                ..used(7.0, 1.0, 8.0)
            })
        );
        let second = ask(&a_subscription(&stub)).await.unwrap();
        assert_eq!(second.usage, Some(used(7.0, 1.0, 8.0)));
    });
}

#[test]
fn rejects_a_chat_completions_stream_chunk_that_carries_an_upstream_error() {
    run(|| async {
        let stub = Stub::one(sse(&[
            r#"data: {"choices":[{"delta":{"content":"partial"}}]}"#,
            r#"data: {"error":{"code":502,"message":"Upstream provider disconnected"},"choices":[{"delta":{"content":""},"finish_reason":"error"}]}"#,
            "data: [DONE]",
            "",
        ]));
        let error = ask(&openai(&stub)).await.unwrap_err();
        assert_matches(
            &error.message,
            "stream failed: 502 Upstream provider disconnected",
            "u",
        );
    });
}

// ═══ provider-features.test.ts ═══════════════════════════════════════════════

fn streams(p: impl IAIProvider + 'static) -> bool {
    Rc::new(p).as_streaming().is_some()
}

#[test]
fn feature_name_supports_streaming_and_has_chat_stream() {
    run(|| async {
        let stub = Stub::one(ok(""));
        for name in [
            "OpenAI",
            "DeepSeek",
            "Groq",
            "Mistral",
            "Kimi",
            "Qwen",
            "MiniMax",
            "Together",
            "Fireworks",
            "OpenCode",
        ] {
            let provider = vendor(name, "key", &stub);
            assert!(provider.capabilities().streaming, "{name}");
            assert!(streams(provider), "{name}");
        }
    });
}

#[test]
fn gemini_supports_streaming_with_thought_signature_capture() {
    run(|| async {
        let gemini = vendor("Gemini", "key", &Stub::one(ok("")));
        assert!(gemini.capabilities().streaming);
        assert!(streams(gemini));
    });
}

#[test]
fn ollama_does_not_support_streaming() {
    run(|| async {
        assert!(!ollama(&Stub::one(ok(""))).capabilities().streaming);
    });
}

#[test]
fn claude_supports_streaming_via_anthropic_sdk() {
    run(|| async {
        let claude = claude("key", &Stub::one(ok("")));
        assert!(claude.capabilities().streaming);
        assert!(streams(claude));
    });
}

#[test]
fn name_sends_max_tokens_expected_in_request_body() {
    run(|| async {
        for (name, model, expected) in [
            ("OpenAI", None, 32_768.0),
            ("OpenAI", Some("gpt-4o"), 4096.0),
            ("DeepSeek", None, 8192.0),
            ("Groq", None, 8192.0),
            ("Mistral", None, 8192.0),
            ("Kimi", None, 16384.0),
            ("Qwen", None, 8192.0),
            ("MiniMax", None, 131_072.0),
            ("Together", None, 4096.0),
            ("Fireworks", None, 4096.0),
            ("OpenCode", None, 16_384.0),
        ] {
            let stub = Stub::one(plain());
            let provider = match model {
                Some(model) => openai_at("key", model, OPENAI_URL, deps(&stub)),
                None => vendor(name, "key", &stub),
            };
            chat(&provider, "test").await.unwrap();
            let body = stub.body(0);
            let sent = number(&body, "max_tokens").or(number(&body, "max_completion_tokens"));
            assert_eq!(sent, Some(expected), "{name} {model:?}");
        }
    });
}

#[test]
fn claudes_cap_is_its_default_models_catalogue_limit() {
    run(|| async {
        let claude = claude("key", &Stub::one(ok("")));
        assert_eq!(claude.capabilities().max_tokens, 128_000.0);
    });
}

/// The stub after `name`'s provider has made one plain call.
async fn called(name: &str) -> Rc<Stub> {
    let stub = Stub::one(plain());
    chat(&vendor(name, "key", &stub), "test").await.unwrap();
    stub
}

#[test]
fn kimi_sends_user_agent_claude_code() {
    run(|| async {
        let stub = called("Kimi").await;
        assert_eq!(
            stub.header(0, "User-Agent").as_deref(),
            Some("claude-code/0.1.0")
        );
        assert_eq!(
            stub.header(0, "Authorization").as_deref(),
            Some("Bearer key")
        );
    });
}

#[test]
fn openai_does_not_send_user_agent() {
    run(|| async {
        assert_eq!(called("OpenAI").await.header(0, "User-Agent"), None);
    });
}

#[test]
fn opencode_sends_user_agent_strada_brain() {
    run(|| async {
        let stub = called("OpenCode").await;
        assert_eq!(
            stub.header(0, "User-Agent").as_deref(),
            Some("Strada.Brain/1.0")
        );
        assert_eq!(
            stub.header(0, "Authorization").as_deref(),
            Some("Bearer key")
        );
    });
}

#[test]
fn mistral_sends_safe_prompt_in_body() {
    run(|| async {
        let body = called("Mistral").await.body(0);
        assert_eq!(body.get("safe_prompt"), Some(&Value::Bool(false)));
    });
}

#[test]
fn qwen_sends_result_format_and_enable_search_in_body() {
    run(|| async {
        let body = called("Qwen").await.body(0);
        assert_eq!(string(&body, "result_format").as_deref(), Some("message"));
        assert_eq!(body.get("enable_search"), Some(&Value::Bool(false)));
    });
}

const REASONED: &str = "<reasoning>\nThinking about this...\n</reasoning>\n\nActual answer here";

/// The assistant message `name` sends for one that carries reasoning.
async fn replayed_reasoning(name: &str) -> String {
    let stub = Stub::one(completion("reply", "stop", 1, 1));
    chat_with(
        &vendor(name, "key", &stub),
        vec![assistant(REASONED, None), user("follow up")],
        Vec::new(),
        None,
    )
    .await
    .unwrap();
    string(&assistant_wire(&stub.body(0)), "content").unwrap()
}

#[test]
fn name_strips_reasoning_blocks_from_assistant_messages() {
    run(|| async {
        for name in ["DeepSeek", "MiniMax"] {
            let content = replayed_reasoning(name).await;
            assert!(!content.contains("<reasoning>"), "{name}: {content}");
            assert!(content.contains("Actual answer here"), "{name}: {content}");
        }
    });
}

#[test]
fn openai_does_not_strip_reasoning_blocks() {
    run(|| async {
        assert!(replayed_reasoning("OpenAI").await.contains("<reasoning>"));
    });
}

#[test]
fn name_has_vision_true() {
    run(|| async {
        let stub = Stub::one(ok(""));
        for name in ["OpenAI", "Gemini", "Kimi", "OpenCode"] {
            assert!(vendor(name, "k", &stub).capabilities().vision, "{name}");
        }
        assert!(claude("k", &stub).capabilities().vision, "Claude");
    });
}

#[test]
fn name_has_vision_false() {
    run(|| async {
        let stub = Stub::one(ok(""));
        for name in [
            "DeepSeek",
            "Groq",
            "Mistral",
            "Qwen",
            "MiniMax",
            "Together",
            "Fireworks",
        ] {
            assert!(!vendor(name, "k", &stub).capabilities().vision, "{name}");
        }
        assert!(!ollama(&stub).capabilities().vision, "Ollama");
    });
}

#[test]
fn retries_on_429_and_reads_the_body_for_diagnostics() {
    run(|| async {
        let stub = Stub::replies(vec![
            reply(429, "rate limit exceeded")
                .header("retry-after", "0")
                .header("x-ratelimit-remaining-requests", "0"),
            plain(),
        ]);
        let result = chat(&vendor("OpenAI", "key", &stub), "test").await.unwrap();
        assert_eq!(text_of(&result), "ok");
        assert_eq!(stub.count(), 2);
        // The 429's body had been read when the second request went out.
        assert!(stub.calls.borrow()[1].reads_before > 0);
    });
}

#[test]
fn retries_on_500() {
    run(|| async {
        let stub = Stub::replies(vec![reply(500, ""), completion("recovered", "stop", 1, 1)]);
        let result = chat(&vendor("OpenAI", "key", &stub), "test").await.unwrap();
        assert_eq!(text_of(&result), "recovered");
        assert_eq!(stub.count(), 2);
    });
}

/// `name`'s call against `status` fails once, naming it.
async fn refused_once(name: &str, status: u16, body: &str) {
    let stub = Stub::one(reply(status, body));
    let error = chat(&vendor(name, "key", &stub), "test").await.unwrap_err();
    assert!(
        error.message.contains(&status.to_string()),
        "{}",
        error.message
    );
    assert_eq!(stub.count(), 1);
}

#[test]
fn does_not_retry_on_400() {
    run(|| async { refused_once("OpenAI", 400, "Bad Request").await });
}

#[test]
fn does_not_retry_on_403() {
    run(|| async { refused_once("Kimi", 403, "Forbidden").await });
}

#[test]
fn caps_retry_after_at_60_seconds() {
    run(|| async {
        let stub = Stub::replies(vec![reply(429, "").header("retry-after", "120"), plain()]);
        let start = sb_rt::date_now();
        chat(&vendor("OpenAI", "key", &stub), "test").await.unwrap();
        let elapsed = sb_rt::date_now() - start;
        assert!((59_000.0..65_000.0).contains(&elapsed), "{elapsed}");
        assert_eq!(stub.count(), 2);
    });
}

#[test]
fn sanitizes_error_text_with_secret_sanitizer() {
    run(|| async {
        let secret = ["sk-", "abc123def456abc123def456"].concat();
        let stub = Stub::one(reply(401, &format!("Invalid API key: {secret}")));
        let error = chat(&vendor("OpenAI", "key", &stub), "test")
            .await
            .unwrap_err();
        assert!(!error.message.contains(&secret), "{}", error.message);
        assert!(
            error.message.contains("[REDACTED_OPENAI_KEY]"),
            "{}",
            error.message
        );
    });
}

#[test]
fn name_calls_expected() {
    run(|| async {
        for (name, expected) in [
            ("OpenAI", "https://api.openai.com/v1/chat/completions"),
            ("DeepSeek", "https://api.deepseek.com/v1/chat/completions"),
            (
                "Gemini",
                "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
            ),
            ("Groq", "https://api.groq.com/openai/v1/chat/completions"),
            ("Mistral", "https://api.mistral.ai/v1/chat/completions"),
            ("Kimi", "https://api.kimi.com/coding/v1/chat/completions"),
            (
                "Qwen",
                "https://dashscope-intl.aliyuncs.com/compatible-mode/v1/chat/completions",
            ),
            ("MiniMax", "https://api.minimax.io/v1/chat/completions"),
            ("Together", "https://api.together.xyz/v1/chat/completions"),
            (
                "Fireworks",
                "https://api.fireworks.ai/inference/v1/chat/completions",
            ),
            ("OpenCode", "https://opencode.ai/zen/v1/chat/completions"),
        ] {
            assert_eq!(called(name).await.url(0), expected, "{name}");
        }
    });
}

const SIGNATURE: &str = r#"[{"type":"google.thought_signature","data":"sig123"}]"#;

/// What `name` makes of a reply whose message is `message`.
async fn parsed(name: &str, message: &str, finish: &str) -> ProviderResponse {
    let stub = Stub::one(ok(&format!(
        r#"{{"choices":[{{"message":{message},"finish_reason":"{finish}"}}],"usage":{{"prompt_tokens":1,"completion_tokens":1}}}}"#
    )));
    chat(&vendor(name, "key", &stub), "test").await.unwrap()
}

/// The assistant message `name` builds from `messages`.
async fn built(name: &str, messages: Vec<ConversationMessage>) -> Value {
    let stub = Stub::one(plain());
    chat_with(&vendor(name, "key", &stub), messages, Vec::new(), None)
        .await
        .unwrap();
    assistant_wire(&stub.body(0))
}

#[test]
fn parse_response_captures_extra_content_as_provider_metadata() {
    run(|| async {
        let message = format!(
            r#"{{"content":null,"tool_calls":[{{"id":"call_1","type":"function","function":{{"name":"test","arguments":"{{}}"}},"extra_content":{SIGNATURE}}}]}}"#
        );
        let result = parsed("Gemini", &message, "tool_calls").await;
        let metadata = result.tool_calls[0].provider_metadata.clone().unwrap();
        assert_json(metadata.get("extra_content").unwrap(), SIGNATURE);
    });
}

#[test]
fn build_messages_echoes_provider_metadata_back_into_tool_calls() {
    run(|| async {
        let metadata = format!(r#"{{"extra_content":{SIGNATURE}}}"#);
        let sent = built(
            "Gemini",
            vec![
                assistant(
                    "",
                    Some(vec![call_of("call_1", "test", "{}", Some(&metadata))]),
                ),
                tool_result("call_1", "result"),
            ],
        )
        .await;
        assert_json(at(&sent, "tool_calls.0.extra_content").unwrap(), SIGNATURE);
    });
}

#[test]
fn build_messages_injects_skip_thought_signature_validator() {
    run(|| async {
        let sent = built(
            "Gemini",
            vec![assistant(
                "",
                Some(vec![call_of("call_1", "test", "{}", None)]),
            )],
        )
        .await;
        assert_json(
            at(&sent, "tool_calls.0.extra_content").unwrap(),
            r#"{"google":{"thought_signature":"skip_thought_signature_validator"}}"#,
        );
    });
}

fn reasoning_of(call: &ToolCall) -> Option<String> {
    call.provider_metadata
        .as_ref()?
        .get("reasoning_content")?
        .as_str()
        .map(JsString::to_string_lossy)
}

#[test]
fn parse_response_captures_reasoning_content_on_the_first_tool_call_only() {
    run(|| async {
        let result = parsed(
            "Kimi",
            r#"{"content":null,"reasoning_content":"Let me think about this...","tool_calls":[{"id":"call_1","type":"function","function":{"name":"file_read","arguments":"{\"path\":\"a.ts\"}"}},{"id":"call_2","type":"function","function":{"name":"file_read","arguments":"{\"path\":\"b.ts\"}"}}]}"#,
            "tool_calls",
        )
        .await;
        assert_eq!(
            reasoning_of(&result.tool_calls[0]).as_deref(),
            Some("Let me think about this...")
        );
        assert!(result.tool_calls[1].provider_metadata.is_none());
    });
}

/// The first call's metadata when a Kimi reply carries this `reasoning_content`.
async fn kimi_metadata(content: &str, reasoning: &str) -> bool {
    let message = format!(
        r#"{{"content":"{content}","reasoning_content":{reasoning},"tool_calls":[{{"id":"call_1","type":"function","function":{{"name":"test","arguments":"{{}}"}}}}]}}"#
    );
    let result = parsed("Kimi", &message, "tool_calls").await;
    result.tool_calls[0].provider_metadata.is_some()
}

#[test]
fn parse_response_omits_provider_metadata_when_reasoning_content_is_null() {
    run(|| async { assert!(!kimi_metadata("Simple answer", "null").await) });
}

#[test]
fn parse_response_omits_provider_metadata_when_reasoning_content_is_empty_string() {
    run(|| async { assert!(!kimi_metadata("answer", r#""""#).await) });
}

#[test]
fn build_messages_echoes_reasoning_content_on_assistant_tool_call_message() {
    run(|| async {
        let call = call_of(
            "call_1",
            "file_read",
            r#"{"path":"test.cs"}"#,
            Some(r#"{"reasoning_content":"I need to read the file first"}"#),
        );
        let sent = built(
            "Kimi",
            vec![
                assistant("", Some(vec![call])),
                tool_result("call_1", "file contents"),
            ],
        )
        .await;
        assert_eq!(
            string(&sent, "reasoning_content").as_deref(),
            Some("I need to read the file first")
        );
    });
}

#[test]
fn build_messages_uses_dot_fallback_for_tool_call_messages_without_reasoning() {
    run(|| async {
        let sent = built(
            "Kimi",
            vec![assistant(
                "no thinking here",
                Some(vec![call_of("call_1", "test", "{}", None)]),
            )],
        )
        .await;
        assert_eq!(string(&sent, "reasoning_content").as_deref(), Some("."));
    });
}

#[test]
fn build_messages_finds_reasoning_content_from_any_tool_call_position() {
    run(|| async {
        let calls = vec![
            call_of("call_1", "a", "{}", None),
            call_of(
                "call_2",
                "b",
                "{}",
                Some(r#"{"reasoning_content":"found it"}"#),
            ),
        ];
        let sent = built("Kimi", vec![assistant("", Some(calls))]).await;
        assert_eq!(
            string(&sent, "reasoning_content").as_deref(),
            Some("found it")
        );
    });
}

#[test]
fn throws_on_null_response_body() {
    run(|| async {
        let stub = Stub::one(Canned {
            status: 200.0,
            headers: Vec::new(),
            body: None,
        });
        let error = ask(&vendor("OpenAI", "key", &stub)).await.unwrap_err();
        assert!(
            error.message.contains("streaming response has no body"),
            "{}",
            error.message
        );
    });
}

// ═══ reasoning-effort.test.ts ════════════════════════════════════════════════

/// `buildRequestBody([], undefined)`, seen on the wire.
async fn body_of(name: &str, env: &[(&str, &str)]) -> Value {
    let stub = Stub::one(plain());
    let provider = match name {
        "OpenCode" => opencode::new(
            "k",
            "qwen3.6-plus",
            opencode::OPENCODE_ZEN_BASE_URL,
            "OpenCode (Zen/Go)",
            deps_env(&stub, env),
        )
        .unwrap(),
        _ => openai_at("k", "gpt-5.2", OPENAI_URL, deps_env(&stub, env)),
    };
    chat_with(&provider, Vec::new(), Vec::new(), None)
        .await
        .unwrap();
    stub.body(0)
}

#[test]
fn reasoning_effort_is_sent_when_the_provider_declares_it() {
    run(|| async {
        let body = body_of("OpenCode", &[]).await;
        assert_eq!(string(&body, "reasoning_effort").as_deref(), Some("low"));
    });
}

#[test]
fn reasoning_effort_is_absent_when_the_provider_does_not() {
    run(|| async {
        assert!(
            body_of("OpenAI", &[])
                .await
                .get("reasoning_effort")
                .is_none()
        );
    });
}

#[test]
fn reasoning_effort_can_be_overridden() {
    run(|| async {
        let body = body_of("OpenCode", &[("OPENCODE_REASONING_EFFORT", "high")]).await;
        assert_eq!(string(&body, "reasoning_effort").as_deref(), Some("high"));
    });
}

// ═══ reasoning-effort-correction.test.ts ═════════════════════════════════════

const OX_ALPHA_400: &str = r#"{"error":{"message":"Error from provider (Console Go): Upstream request failed: [1210] This model always engages in thinking and cannot be disabled; please use low, high, or max"}}"#;

fn ox_alpha(stub: &Rc<Stub>, label: &str) -> OpenAiProvider {
    opencode::new(
        "key",
        "ox-alpha-free",
        opencode::OPENCODE_ZEN_BASE_URL,
        label,
        deps(stub),
    )
    .unwrap()
}

/// An endpoint that refuses `reasoning_effort: "low"`.
fn rejecting_low(respond: Canned) -> Rc<Stub> {
    Stub::answering(move |_, call| {
        if string(&call.json(), "reasoning_effort").as_deref() == Some("low") {
            reply(400, OX_ALPHA_400)
        } else {
            respond.clone()
        }
    })
}

fn effort(stub: &Stub, n: usize) -> Option<String> {
    string(&stub.body(n), "reasoning_effort")
}

#[test]
fn retries_once_with_the_value_the_endpoint_named() {
    run(|| async {
        let stub = rejecting_low(plain());
        let result = chat(&ox_alpha(&stub, "OpenCode (Zen/Go)"), "hi")
            .await
            .unwrap();
        assert_eq!(text_of(&result), "ok");
        assert_eq!(stub.count(), 2);
        assert_eq!(effort(&stub, 0).as_deref(), Some("low"));
        assert_eq!(effort(&stub, 1).as_deref(), Some("high"));
    });
}

#[test]
fn does_not_pay_the_rejection_again_for_the_rest_of_the_session() {
    run(|| async {
        let stub = rejecting_low(plain());
        let provider = ox_alpha(&stub, "OpenCode (Zen/Go)");
        chat(&provider, "hi").await.unwrap();
        chat(&provider, "again").await.unwrap();
        assert_eq!(stub.count(), 3);
        assert_eq!(effort(&stub, 2).as_deref(), Some("high"));
    });
}

#[test]
fn says_what_happened_naming_both_values() {
    run(|| async {
        let stub = rejecting_low(plain());
        // A label of its own: the log ring is the process's.
        chat(&ox_alpha(&stub, "OpenCode (says)"), "hi")
            .await
            .unwrap();
        let entry = sb_log::logger::get_log_ring_buffer()
            .into_iter()
            .rfind(|e| {
                e.level == sb_log::logger::Level::Warn
                    && e.message.to_string_lossy().starts_with("OpenCode (says)")
            })
            .unwrap();
        let meta = Value::Object(entry.meta.unwrap());
        assert_eq!(string(&meta, "rejected").as_deref(), Some("low"));
        assert_eq!(string(&meta, "nowUsing").as_deref(), Some("high"));
        assert_eq!(string(&meta, "model").as_deref(), Some("ox-alpha-free"));
    });
}

#[test]
fn keeps_the_streaming_path_corrected_too() {
    run(|| async {
        let stub = rejecting_low(sse(&[
            r#"data: {"choices":[{"delta":{"content":"ok"}}]}"#,
            "",
            "data: [DONE]",
            "",
            "",
        ]));
        let (result, _) = stream(&ox_alpha(&stub, "OpenCode (Zen/Go)"), None).await;
        result.unwrap();
        assert_eq!(stub.count(), 2);
        assert_eq!(stub.body(0).get("stream"), Some(&Value::Bool(true)));
        assert_eq!(stub.body(1).get("stream"), Some(&Value::Bool(true)));
        assert_eq!(effort(&stub, 1).as_deref(), Some("high"));
    });
}

#[test]
fn errors_that_are_not_this_one_are_raised_without_a_second_request() {
    run(|| async {
        let stub = Stub::one(reply(400, "max_tokens is too large"));
        let error = chat(&ox_alpha(&stub, "OpenCode"), "hi").await.unwrap_err();
        assert!(
            error.message.contains("max_tokens is too large"),
            "{}",
            error.message
        );
        assert_eq!(stub.count(), 1);
    });
}

#[test]
fn errors_that_are_not_this_one_do_not_leave_the_provider_altered() {
    run(|| async {
        let down = Rc::new(Cell::new(true));
        let failing = down.clone();
        let stub = Stub::answering(move |_, _| {
            if failing.get() {
                reply(503, "upstream unavailable").header("retry-after", "0")
            } else {
                plain()
            }
        });
        let provider = ox_alpha(&stub, "OpenCode");
        chat(&provider, "hi").await.unwrap_err();
        let failed = stub.count();
        down.set(false);
        chat(&provider, "hi").await.unwrap();
        assert_eq!(effort(&stub, failed).as_deref(), Some("low"));
    });
}

// ═══ structured-output.test.ts ═══════════════════════════════════════════════

const SCHEMA: &str = r#"{"type":"object","properties":{"approved":{"type":"boolean"}},"required":["approved"],"additionalProperties":false}"#;

fn schema() -> Option<ProviderCallOptions> {
    Some(ProviderCallOptions {
        response_schema: Some(ResponseSchema {
            name: "verdict".to_owned(),
            schema: value(SCHEMA).as_object().unwrap().clone(),
        }),
        ..ProviderCallOptions::default()
    })
}

/// An Anthropic reply with this `usage`.
fn anthropic(usage: &str) -> Canned {
    ok(&format!(
        r#"{{"id":"msg_1","type":"message","role":"assistant","model":"claude","content":[{{"type":"text","text":"ok"}}],"stop_reason":"end_turn","usage":{usage}}}"#
    ))
    .header("content-type", "application/json")
}

const SMALL: &str = r#"{"input_tokens":1,"output_tokens":1}"#;

async fn claude_request(options: Option<ProviderCallOptions>) -> Value {
    let stub = Stub::one(anthropic(SMALL));
    chat_with(
        &claude("test-api-key", &stub),
        vec![user("hi")],
        Vec::new(),
        options,
    )
    .await
    .unwrap();
    stub.body(0)
}

#[test]
fn sends_the_schema_as_output_config_format() {
    run(|| async {
        let request = claude_request(schema()).await;
        assert_json(
            at(&request, "output_config").unwrap(),
            &format!(r#"{{"format":{{"type":"json_schema","schema":{SCHEMA}}}}}"#),
        );
        assert!(request.get("output_format").is_none());
    });
}

#[test]
fn omits_the_field_entirely_when_no_schema_is_requested() {
    run(|| async {
        assert!(claude_request(None).await.get("output_config").is_none());
    });
}

#[test]
fn declares_the_capability() {
    run(|| async {
        let claude = claude("k", &Stub::one(ok("")));
        assert_eq!(claude.capabilities().structured_output, Some(true));
    });
}

#[test]
fn does_not_send_response_format_from_a_subclass_that_declares_no_support() {
    run(|| async {
        let stub = Stub::one(plain());
        let provider = vendor("DeepSeek", &test_key(), &stub);
        assert_ne!(provider.capabilities().structured_output, Some(true));
        chat_with(&provider, Vec::new(), Vec::new(), schema())
            .await
            .unwrap();
        assert!(stub.body(0).get("response_format").is_none());
    });
}

/// `buildRequestBody([], undefined, schema)` of an api-key gpt-5.4.
async fn openai_body(options: Option<ProviderCallOptions>) -> Value {
    let stub = Stub::one(plain());
    let provider = openai_at(test_key().as_str(), "gpt-5.4", OPENAI_URL, deps(&stub));
    chat_with(&provider, Vec::new(), Vec::new(), options)
        .await
        .unwrap();
    stub.body(0)
}

#[test]
fn sends_response_format_json_schema_with_strict_decoding_on_chat_completions() {
    run(|| async {
        assert_json(
            at(&openai_body(schema()).await, "response_format").unwrap(),
            &format!(
                r#"{{"type":"json_schema","json_schema":{{"name":"verdict","schema":{SCHEMA},"strict":true}}}}"#
            ),
        );
    });
}

#[test]
fn omits_response_format_when_no_schema_is_requested() {
    run(|| async {
        assert!(openai_body(None).await.get("response_format").is_none());
    });
}

#[test]
fn uses_the_responses_apis_text_format_on_the_subscription_path() {
    run(|| async {
        let stub = Stub::one(completed("ok", ONE_ONE));
        let provider = subscribed(auth("token", "account-id"), "gpt-5.4", deps(&stub));
        chat_with(&provider, Vec::new(), Vec::new(), schema())
            .await
            .unwrap();
        let body = stub.body(0);
        assert_json(
            at(&body, "text").unwrap(),
            &format!(
                r#"{{"format":{{"type":"json_schema","name":"verdict","schema":{SCHEMA},"strict":true}}}}"#
            ),
        );
        assert!(body.get("response_format").is_none());
    });
}

// ═══ token-usage-contract.test.ts ════════════════════════════════════════════

/// The invariants every provider's usage must satisfy.
fn contract(usage: &TokenUsage) -> Result<(), &'static str> {
    let cached = usage.cache_creation_input_tokens.unwrap_or(0.0)
        + usage.cache_read_input_tokens.unwrap_or(0.0);
    if usage.total_tokens != usage.input_tokens + usage.output_tokens {
        return Err("totalTokens = inputTokens + outputTokens");
    }
    if cached > usage.input_tokens {
        return Err("cache fields are subsets of inputTokens");
    }
    Ok(())
}

/// Claude's usage for a reply carrying `usage`.
async fn claude_usage(usage: &str) -> TokenUsage {
    let stub = Stub::one(anthropic(usage));
    chat(&claude("test-api-key", &stub), "hi")
        .await
        .unwrap()
        .usage
        .unwrap()
}

#[test]
fn normalises_anthropics_split_counters_into_a_whole_prompt_input_tokens() {
    run(|| async {
        let usage = claude_usage(
            r#"{"input_tokens":100,"output_tokens":50,"cache_creation_input_tokens":200,"cache_read_input_tokens":700}"#,
        )
        .await;
        assert_eq!(
            usage,
            TokenUsage {
                cache_creation_input_tokens: Some(200.0),
                cache_read_input_tokens: Some(700.0),
                ..used(1000.0, 50.0, 1050.0)
            }
        );
        contract(&usage).unwrap();
    });
}

#[test]
fn omits_the_cache_fields_entirely_when_anthropic_reports_no_caching() {
    run(|| async {
        let usage = claude_usage(r#"{"input_tokens":100,"output_tokens":50}"#).await;
        assert_eq!(usage, used(100.0, 50.0, 150.0));
        contract(&usage).unwrap();
    });
}

#[test]
fn keeps_a_cache_read_anthropic_reports_as_0_and_leaves_out_null() {
    run(|| async {
        let miss = claude_usage(
            r#"{"input_tokens":100,"output_tokens":50,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}"#,
        )
        .await;
        assert_eq!(
            miss,
            TokenUsage {
                cache_read_input_tokens: Some(0.0),
                ..used(100.0, 50.0, 150.0)
            }
        );
        contract(&miss).unwrap();
        let unreported = claude_usage(
            r#"{"input_tokens":100,"output_tokens":50,"cache_read_input_tokens":null}"#,
        )
        .await;
        assert_eq!(unreported, used(100.0, 50.0, 150.0));
    });
}

#[test]
fn accepts_the_already_subset_shape_openai_and_deepseek_report() {
    contract(&TokenUsage {
        cache_read_input_tokens: Some(900.0),
        ..used(1000.0, 50.0, 1050.0)
    })
    .unwrap();
}

#[test]
fn would_reject_the_pre_normalisation_anthropic_shape() {
    assert!(
        contract(&TokenUsage {
            cache_creation_input_tokens: Some(200.0),
            cache_read_input_tokens: Some(700.0),
            ..used(100.0, 50.0, 1050.0)
        })
        .is_err()
    );
}

// ═══ call-options-contract.test.ts ═══════════════════════════════════════════

#[test]
fn chat_sends_max_tokens_123_as_param() {
    run(|| async {
        let official = "max_completion_tokens";
        let table = [
            ("openai (official host)", official, "OpenAI"),
            ("openai-compatible host", "max_tokens", ""),
            ("deepseek", "max_tokens", "DeepSeek"),
            ("kimi", "max_tokens", "Kimi"),
            ("groq", "max_tokens", "Groq"),
            ("mistral", "max_tokens", "Mistral"),
            ("qwen", "max_tokens", "Qwen"),
            ("minimax", "max_tokens", "MiniMax"),
            ("together", "max_tokens", "Together"),
            ("fireworks", "max_tokens", "Fireworks"),
            ("openrouter", "max_tokens", "OpenRouter"),
            ("opencode", "max_tokens", "OpenCode"),
            ("gemini", "max_tokens", "Gemini"),
        ];
        for (label, param, name) in table {
            let stub = Stub::one(plain());
            let provider = match name {
                "" => openai_at(
                    test_key().as_str(),
                    "m",
                    "https://llm.example.test/v1",
                    deps(&stub),
                ),
                "OpenAI" => openai(&stub),
                name => vendor(name, "k", &stub),
            };
            chat_with(&provider, vec![user("hi")], Vec::new(), capped(123.0))
                .await
                .unwrap();
            assert_eq!(number(&stub.body(0), param), Some(123.0), "{label}");
        }
    });
}

fn chat_completion_events() -> Canned {
    sse(&[
        r#"data: {"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#,
        "",
        "data: [DONE]",
        "",
        "",
    ])
}

#[test]
fn gemini_its_own_chat_stream_sends_max_tokens_123() {
    run(|| async {
        let stub = Stub::one(chat_completion_events());
        let (result, _) = stream(&vendor("Gemini", "k", &stub), capped(123.0)).await;
        assert_eq!(text_of(&result.unwrap()), "ok");
        assert_eq!(number(&stub.body(0), "max_tokens"), Some(123.0));
    });
}

#[test]
fn the_per_call_cap_never_raises_the_configured_one() {
    run(|| async {
        let stub = Stub::one(plain());
        chat_with(
            &vendor("Mistral", "k", &stub),
            vec![user("hi")],
            Vec::new(),
            capped(10_000_000.0),
        )
        .await
        .unwrap();
        assert_eq!(number(&stub.body(0), "max_tokens"), Some(8192.0));
    });
}

#[test]
fn claude_chat_sends_max_tokens_123() {
    run(|| async {
        let request = claude_request(capped(123.0)).await;
        assert_eq!(number(&request, "max_tokens"), Some(123.0));
    });
}

/// A streamed Anthropic reply saying `ok`.
fn anthropic_events() -> Canned {
    let events = [
        (
            "message_start",
            r#"{"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude","content":[],"stop_reason":null,"usage":{"input_tokens":1,"output_tokens":1}}}"#,
        ),
        (
            "content_block_start",
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ok"}}"#,
        ),
        (
            "content_block_stop",
            r#"{"type":"content_block_stop","index":0}"#,
        ),
        (
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}"#,
        ),
        ("message_stop", r#"{"type":"message_stop"}"#),
    ];
    let body: String = events
        .iter()
        .map(|(name, data)| format!("event: {name}\ndata: {data}\n\n"))
        .collect();
    ok(&body).header("content-type", "text/event-stream")
}

#[test]
fn claude_chat_stream_sends_max_tokens_123() {
    run(|| async {
        let stub = Stub::one(anthropic_events());
        let (result, _) = stream(&claude("test-key", &stub), capped(123.0)).await;
        assert_eq!(text_of(&result.unwrap()), "ok");
        assert_eq!(number(&stub.body(0), "max_tokens"), Some(123.0));
    });
}

#[test]
fn claude_without_a_per_call_cap_the_configured_one_is_sent() {
    run(|| async {
        let stub = Stub::replies(vec![anthropic_events(), anthropic(SMALL)]);
        let provider = claude("test-key", &stub);
        stream(&provider, None).await.0.unwrap();
        assert_eq!(
            number(&stub.body(0), "max_tokens"),
            Some(provider.capabilities().max_tokens)
        );
        chat(&provider, "hi").await.unwrap();
        assert_eq!(
            number(&stub.body(1), "max_tokens"),
            Some(CLAUDE_NONSTREAMING_MAX_TOKENS)
        );
    });
}

#[test]
fn ollama_chat_sends_num_predict_123() {
    run(|| async {
        let stub = Stub::one(ok(
            r#"{"message":{"content":"ok"},"prompt_eval_count":1,"eval_count":1}"#,
        ));
        chat_with(&ollama(&stub), vec![user("hi")], Vec::new(), capped(123.0))
            .await
            .unwrap();
        assert_eq!(number(&stub.body(0), "options.num_predict"), Some(123.0));
    });
}

/// A retryable 429 whose `Retry-After` keeps the test fast.
fn rate_limited() -> Canned {
    reply(429, "slow down").header("retry-after", "0.001")
}

/// Options with an `onBackoff`, and the statuses it was told.
fn watching(max_tokens: Option<f64>) -> (Option<ProviderCallOptions>, Rc<RefCell<Vec<f64>>>) {
    let statuses = Rc::new(RefCell::new(Vec::new()));
    let kept = statuses.clone();
    let on_backoff = Rc::new(move |info: BackoffInfo| kept.borrow_mut().push(info.status));
    let options = ProviderCallOptions {
        hooks: ProviderCallHooks {
            on_backoff: Some(on_backoff),
        },
        max_tokens,
        ..ProviderCallOptions::default()
    };
    (Some(options), statuses)
}

#[test]
fn gemini_its_own_chat_stream_reports_a_429_backoff() {
    run(|| async {
        let stub = Stub::replies(vec![rate_limited(), chat_completion_events()]);
        let (options, statuses) = watching(None);
        let (result, _) = stream(&vendor("Gemini", "k", &stub), options).await;
        assert_eq!(text_of(&result.unwrap()), "ok");
        assert!(statuses.borrow().contains(&429.0));
    });
}

#[test]
fn codex_subscription_chat_reports_a_429_backoff() {
    run(|| async {
        let stub = Stub::replies(vec![
            rate_limited(),
            sse(&[
                "event: response.output_text.delta",
                r#"data: {"delta":"ok"}"#,
                "",
                "event: response.completed",
                r#"data: {"response":{"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}}}"#,
                "",
                "",
            ]),
        ]);
        let (options, statuses) = watching(Some(123.0));
        let result = chat_with(&subscription(&stub), vec![user("hi")], Vec::new(), options)
            .await
            .unwrap();
        assert_eq!(text_of(&result), "ok");
        assert!(statuses.borrow().contains(&429.0));
        assert!(stub.body(1).get("max_output_tokens").is_none());
    });
}

// ═══ tool-pairing.test.ts, the Codex adapter ═════════════════════════════════

#[test]
fn codex_responses_every_function_call_has_a_function_call_output() {
    run(|| async {
        let stub = Stub::one(completed("ok", ONE_ONE));
        let read = |id: &str| call_of(id, "file_read", &format!(r#"{{"path":"{id}.cs"}}"#), None);
        // A dangling call: the run aborted before its result was recorded.
        let dangling = vec![
            user("read both"),
            assistant("", Some(vec![read("a"), read("b")])),
            tool_result("a", "ok"),
            user("and then?"),
        ];
        chat_with(&subscription(&stub), dangling, Vec::new(), None)
            .await
            .unwrap();

        let body = stub.body(0);
        let input = match body.get("input") {
            Some(Value::Array(items)) => items.clone(),
            other => panic!("no input: {other:?}"),
        };
        let ids = |kind: &str| -> Vec<String> {
            input
                .iter()
                .filter(|item| item.get("type").and_then(Value::as_str) == Some(&kind.into()))
                .filter_map(|item| item.get("call_id").and_then(Value::as_str))
                .map(JsString::to_string_lossy)
                .collect()
        };
        assert_eq!(ids("function_call"), ["a", "b"]);
        assert_eq!(ids("function_call_output"), ["a", "b"]);
    });
}

// ═══ codex-refresh-on-401.test.ts ════════════════════════════════════════════
// The original mocks the two calls of the auth module. Here a real auth file is read, and the
// token endpoint is one more URL of the stub.

const ISSUER: &str = "https://auth.openai.com";

fn access_token(tag: &str) -> String {
    jwt(
        3600,
        &format!(r#","iss":"{ISSUER}","client_id":"app_TESTclient","jti":"{tag}""#),
    )
}

/// The provider's calls without the token endpoint's: the bearer of each.
fn bearers(stub: &Stub) -> Vec<String> {
    stub.calls
        .borrow()
        .iter()
        .filter(|c| c.url == RESPONSES_URL)
        .filter_map(|c| c.header("Authorization").map(str::to_owned))
        .collect()
}

fn refreshes(stub: &Stub) -> usize {
    stub.calls
        .borrow()
        .iter()
        .filter(|c| c.url.starts_with(ISSUER))
        .count()
}

/// A seat on an auth file holding the old token, and a server that answers the chat calls with
/// `answers` in order and the token endpoint with `renewal`.
fn refresh_case(
    renewal: Canned,
    answers: Vec<Canned>,
) -> (sb_replay::TempDir, Rc<Stub>, OpenAiProvider, String) {
    let dir = sb_replay::TempDir::new().unwrap();
    let auth_file = dir.join("auth.json");
    let old = access_token("old");
    std::fs::write(
        &auth_file,
        format!(
            r#"{{"tokens":{{"access_token":"{old}","account_id":"acct","refresh_token":"rt_original"}}}}"#
        ),
    )
    .unwrap();
    let asked = Cell::new(0_usize);
    let stub = Stub::answering(move |_, call| {
        if call.url.starts_with(ISSUER) {
            return renewal.clone();
        }
        let n = asked.replace(asked.get() + 1);
        answers[n.min(answers.len() - 1)].clone()
    });
    let auth = ChatGptSubscriptionAuth {
        auth_file: Some(auth_file),
        ..ChatGptSubscriptionAuth::default()
    };
    let provider = subscribed(auth, "gpt-5.2", deps(&stub));
    (dir, stub, provider, old)
}

fn renewed(token: &str) -> Canned {
    ok(&format!(r#"{{"access_token":"{token}"}}"#))
}

fn unauthorized() -> Canned {
    reply(401, r#"{"detail":"token invalidated"}"#)
}

#[test]
fn refreshes_after_a_401_and_answers_with_the_renewed_token() {
    run(|| async {
        let new = access_token("new");
        let pong = sse(&[
            "event: response.output_text.delta",
            r#"data: {"delta":"pong"}"#,
            "",
            "event: response.completed",
            r#"data: {"response":{"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2},"output":[]}}"#,
            "",
        ]);
        let (_dir, stub, provider, old) = refresh_case(renewed(&new), vec![unauthorized(), pong]);

        let result = chat(&provider, "ping").await.unwrap();

        assert_eq!(text_of(&result), "pong");
        assert_eq!(refreshes(&stub), 1);
        assert_eq!(
            bearers(&stub),
            [format!("Bearer {old}"), format!("Bearer {new}")]
        );
    });
}

#[test]
fn surfaces_the_401_when_the_refresh_fails_without_retrying() {
    run(|| async {
        let revoked = reply(400, r#"{"error":"refresh_token revoked"}"#);
        let (_dir, stub, provider, _) = refresh_case(revoked, vec![unauthorized()]);

        let error = chat(&provider, "ping").await.unwrap_err();

        assert!(error.to_string().contains("401"), "{error}");
        assert_eq!(bearers(&stub).len(), 1);
    });
}

#[test]
fn retries_at_most_once_when_the_renewed_token_is_rejected_too() {
    run(|| async {
        let (_dir, stub, provider, _) =
            refresh_case(renewed(&access_token("new")), vec![unauthorized()]);

        let error = chat(&provider, "ping").await.unwrap_err();

        assert!(error.to_string().contains("401"), "{error}");
        assert_eq!(refreshes(&stub), 1);
        assert_eq!(bearers(&stub).len(), 2);
    });
}

// ═══ call-options-contract.test.ts, the fallback chain ═══════════════════════

#[test]
fn the_fallback_chain_still_tells_its_caller_about_a_backoff_it_handled() {
    run(|| async {
        let stub = Stub::replies(vec![rate_limited(), plain()]);
        let health =
            ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
        let chain = FallbackChainProvider::new(
            vec![Rc::new(vendor("Mistral", "k", &stub)) as Rc<dyn IAIProvider>],
            FallbackChainOptions::default(),
            &health,
        )
        .unwrap();
        let (options, statuses) = watching(Some(123.0));

        let result = chat_with(&chain, vec![user("hi")], Vec::new(), options)
            .await
            .unwrap();

        assert_eq!(text_of(&result), "ok");
        assert!(statuses.borrow().contains(&429.0));
        assert_eq!(stub.body(1).get("max_tokens"), Some(&Value::Number(123.0)));
    });
}
