//! Replays the cases recorded from the TypeScript original by
//! `rust/fixtures/sb-providers/W3-PRV2/record.ts`: the same answers from a server on this machine,
//! and the same requests, results, errors, chunks, log lines and backoffs expected. One test,
//! since the logger's ring buffer is the process's.
#![allow(clippy::unwrap_used, clippy::string_slice)]

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallHooks, ProviderCallOptions, ResponseSchema,
};
use sb_contracts::types::index::ImageSource;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::runtime_paths::Env;
use sb_net::net::{Client, Fetch, RequestInit, Response, Thrown};
use sb_providers::agents::providers::chat_scope::with_chat_scope;
use sb_providers::agents::providers::claude::{ClaudeAuth, ClaudeProvider};
use sb_providers::agents::providers::http::Http;
use sb_providers::agents::providers::ollama::OllamaProvider;
use sb_providers::agents::providers::openai::{
    ChatGptSubscriptionAuth, OpenAiProvider, OpenAiProviderAuth, ProviderDeps,
};
use sb_providers::agents::providers::{
    deepseek, fireworks, gemini, groq, kimi, minimax, mistral, opencode, openrouter, qwen, together,
};
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};
use sb_replay::sink::{Body, Reply, Sink};
use sb_rt::{AbortController, AbortReason, AbortSignal, Task, run};

// ─── the fixture ─────────────────────────────────────────────────────────────

fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key)?.as_str().map(JsString::to_string_lossy)
}

fn js(value: &Value, key: &str) -> JsString {
    value
        .get(key)
        .and_then(Value::as_str)
        .cloned()
        .unwrap_or_else(|| "".into())
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    match value.get(key) {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

fn record(value: &Value, key: &str) -> Object {
    value
        .get(key)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .filter(|(_, v)| *v != Value::Undefined)
            .collect(),
    )
}

/// Keys sorted: which keys a result has and what they hold is compared.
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

fn message(value: &Value) -> ConversationMessage {
    if text(value, "role").as_deref() == Some("assistant") {
        let calls = value.get("tool_calls").map(|_| {
            list(value, "tool_calls")
                .iter()
                .map(|call| ToolCall {
                    id: text(call, "id").unwrap().into(),
                    name: text(call, "name").unwrap(),
                    input: record(call, "input").into(),
                    provider_metadata: call
                        .get("providerMetadata")
                        .and_then(Value::as_object)
                        .cloned(),
                })
                .collect()
        });
        return ConversationMessage::Assistant(AssistantMessage {
            content: js(value, "content"),
            tool_calls: calls,
            stop_reason: None,
        });
    }
    let content = match value.get("content") {
        Some(Value::String(s)) => UserContent::Text(s.clone()),
        _ => UserContent::Blocks(list(value, "content").iter().map(block).collect()),
    };
    ConversationMessage::User(UserMessage { content })
}

fn block(value: &Value) -> MessageContent {
    match text(value, "type").as_deref() {
        Some("text") => MessageContent::Text {
            text: js(value, "text"),
        },
        Some("image") => {
            let source = value.get("source").unwrap();
            MessageContent::Image {
                source: match text(source, "type").as_deref() {
                    Some("base64") => ImageSource::Base64 {
                        media_type: text(source, "media_type").unwrap(),
                        data: text(source, "data").unwrap(),
                    },
                    _ => ImageSource::Url {
                        url: text(source, "url").unwrap(),
                    },
                },
            }
        }
        _ => MessageContent::ToolResult {
            tool_use_id: text(value, "tool_use_id").unwrap().into(),
            content: js(value, "content"),
            is_error: value.get("is_error").map(|v| *v == Value::Bool(true)),
        },
    }
}

fn tool(value: &Value) -> ToolDefinition {
    ToolDefinition {
        name: text(value, "name").unwrap(),
        description: text(value, "description").unwrap(),
        input_schema: record(value, "input_schema"),
    }
}

// ─── results ─────────────────────────────────────────────────────────────────

fn usage(u: &TokenUsage) -> Value {
    let maybe = |n: Option<f64>| n.map_or(Value::Undefined, sb_replay::number);
    obj(vec![
        ("inputTokens", sb_replay::number(u.input_tokens)),
        ("outputTokens", sb_replay::number(u.output_tokens)),
        ("totalTokens", sb_replay::number(u.total_tokens)),
        (
            "cacheCreationInputTokens",
            maybe(u.cache_creation_input_tokens),
        ),
        ("cacheReadInputTokens", maybe(u.cache_read_input_tokens)),
        (
            "cacheReadField",
            u.cache_read_field
                .as_deref()
                .map_or(Value::Undefined, Value::from),
        ),
    ])
}

fn response(r: ProviderResponse) -> Value {
    let calls = r
        .tool_calls
        .into_iter()
        .map(|c| {
            obj(vec![
                ("id", c.id.clone()),
                ("name", c.name.as_str().into()),
                ("input", c.input),
                (
                    "providerMetadata",
                    c.provider_metadata.map_or(Value::Undefined, Value::Object),
                ),
            ])
        })
        .collect();
    obj(vec![
        ("text", Value::String(r.text)),
        ("toolCalls", Value::Array(calls)),
        ("stopReason", r.stop_reason.as_str().into()),
        ("usage", r.usage.map_or(Value::Undefined, |u| usage(&u))),
    ])
}

fn served(m: ServedModel) -> Value {
    let maybe = |n: Option<f64>| n.map_or(Value::Undefined, sb_replay::number);
    let word = |s: Option<String>| s.map_or(Value::Undefined, |s| s.as_str().into());
    obj(vec![
        ("id", m.id.as_str().into()),
        ("type", word(m.r#type)),
        ("createdAt", maybe(m.created_at)),
        ("contextWindow", maybe(m.context_window)),
        ("maxOutput", maybe(m.max_output)),
        ("status", word(m.status)),
    ])
}

fn capabilities(c: ProviderCapabilities) -> Value {
    let flag = |b: Option<bool>| b.map_or(Value::Undefined, Value::Bool);
    let maybe = |n: Option<f64>| n.map_or(Value::Undefined, sb_replay::number);
    obj(vec![
        ("maxTokens", sb_replay::number(c.max_tokens)),
        ("streaming", c.streaming.into()),
        ("structuredStreaming", c.structured_streaming.into()),
        ("toolCalling", c.tool_calling.into()),
        ("vision", c.vision.into()),
        ("systemPrompt", c.system_prompt.into()),
        ("contextWindow", maybe(c.context_window)),
        ("thinkingSupported", flag(c.thinking_supported)),
        ("structuredOutput", flag(c.structured_output)),
        (
            "reasoningEffort",
            c.reasoning_effort
                .map_or(Value::Undefined, |e| e.as_str().into()),
        ),
        ("firstResponseTimeoutMs", maybe(c.first_response_timeout_ms)),
        (
            "specialFeatures",
            c.special_features.map_or(Value::Undefined, |f| {
                Value::Array(f.iter().map(|s| s.as_str().into()).collect())
            }),
        ),
    ])
}

// ─── collaborators ───────────────────────────────────────────────────────────

/// `random()` of `recorder.mjs`.
fn mulberry32(state: &Cell<u32>) -> f64 {
    let next = state.get().wrapping_add(0x6d2b_79f5);
    state.set(next);
    let mut t = (next ^ (next >> 15)).wrapping_mul(next | 1);
    t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
    f64::from(t ^ (t >> 14)) / 4_294_967_296.0
}

/// The hosts the clients name for themselves go to the server too.
struct Local {
    origin: String,
    random: Cell<u32>,
}

impl Fetch for Local {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let url = ["https://chatgpt.com", "https://auth.openai.com"]
            .iter()
            .find_map(|host| Some(format!("{}{}", self.origin, url.strip_prefix(host)?)))
            .unwrap_or_else(|| url.to_owned());
        Client::global().fetch(&url, init)
    }

    fn random(&self) -> f64 {
        mulberry32(&self.random)
    }
}

/// `codex --version`, as the fake on the recorder's `PATH` answers it.
struct Codex;

impl SpawnSync for Codex {
    fn spawn_sync(&self, _: &str, _: &[&str], _: SyncOptions) -> Result<SyncResult, AppError> {
        Ok(SyncResult {
            status: Some(0),
            stdout: Some("codex-cli 0.150.0\n".to_owned()),
            ..SyncResult::default()
        })
    }
}

/// A piece of a body: text, bytes, or a long run of one text.
fn bytes_of(chunk: &Value) -> Vec<u8> {
    if let Some(hex) = text(chunk, "hex") {
        return hex
            .as_bytes()
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
    }
    if let Some(fill) = text(chunk, "fill") {
        let times = chunk.get("times").and_then(Value::as_number).unwrap();
        return fill.repeat(times as usize).into_bytes();
    }
    chunk.as_str().unwrap().to_string_lossy().into_bytes()
}

fn script(replies: Vec<Value>) -> sb_replay::sink::Responder {
    let mut served = 0;
    Box::new(move |_| {
        let reply = &replies[served.min(replies.len() - 1)];
        served += 1;
        if let Some(ms) = reply.get("delayMs").and_then(Value::as_number) {
            std::thread::sleep(std::time::Duration::from_millis(ms as u64));
        }
        let is = |key: &str| reply.get(key) == Some(&Value::Bool(true));
        let mut pieces: Vec<(u64, Vec<u8>)> = Vec::new();
        let mut silence = 0;
        for chunk in list(reply, "chunks") {
            match chunk.get("waitMs").and_then(Value::as_number) {
                Some(ms) => silence = ms as u64,
                None => pieces.push((std::mem::take(&mut silence), bytes_of(chunk))),
            }
        }
        let paced = pieces.iter().any(|(silence, _)| *silence > 0);
        let mut headers: Vec<(String, String)> = reply
            .get("headers")
            .and_then(Value::as_object)
            .map(|h| {
                h.iter()
                    .map(|(k, v)| (k.to_string_lossy(), v.as_str().unwrap().to_string_lossy()))
                    .collect()
            })
            .unwrap_or_else(|| vec![("content-type".to_owned(), "application/json".to_owned())]);
        headers.push(("connection".to_owned(), "close".to_owned()));
        let status = reply
            .get("status")
            .and_then(Value::as_number)
            .unwrap_or(200.0) as u16;
        // An answer with a length of its own, or one that has no body at all.
        let whole = status == 204 || headers.iter().any(|(name, _)| name == "content-length");
        headers.retain(|(name, _)| name != "content-length");
        let whole_pieces = || pieces.iter().map(|(_, piece)| piece.clone()).collect();
        Some(Reply {
            status,
            headers,
            body: if is("nothing") {
                Body::Nothing
            } else if is("broken") {
                Body::Broken(whole_pieces())
            } else if whole {
                Body::Whole(whole_pieces().concat())
            } else if paced {
                Body::Paced(pieces)
            } else {
                Body::Stream(whole_pieces())
            },
        })
    })
}

enum Built {
    Claude(ClaudeProvider),
    OpenAi(OpenAiProvider),
    Ollama(OllamaProvider),
}

impl Built {
    fn provider(&self) -> Rc<dyn IAIProvider> {
        match self {
            Built::Claude(p) => Rc::new(p.clone()),
            Built::OpenAi(p) => Rc::new(p.clone()),
            Built::Ollama(p) => Rc::new(p.clone()),
        }
    }

    fn streaming(&self) -> Option<Rc<dyn IStreamingProvider>> {
        self.provider().as_streaming()
    }
}

fn build(
    input: &Value,
    work: &str,
    origin: &str,
    http: Http,
    env: &Env,
) -> Result<Built, AppError> {
    let vendor = text(input, "vendor").unwrap();
    let model = text(input, "model").unwrap();
    let auth = input.get("auth").cloned().unwrap_or(Value::Null);
    let base = match vendor.as_str() {
        "gemini" => "/base/v1beta/openai",
        "kimi" => "/base/coding/v1",
        "ollama" | "claude" => "/base",
        _ => "/base/v1",
    };
    let base = match text(input, "base") {
        Some(base) => base.replace("{ORIGIN}", origin),
        None => format!("{origin}{base}"),
    };
    let deps = ProviderDeps {
        http: http.clone(),
        env: env.clone(),
        spawn_sync: Rc::new(Codex),
    };
    let key = auth
        .as_str()
        .map(JsString::to_string_lossy)
        .unwrap_or_default();
    Ok(match vendor.as_str() {
        "claude" => {
            let auth = match text(&auth, "mode").as_deref() {
                Some("claude-subscription") => {
                    ClaudeAuth::Subscription(text(&auth, "authToken").unwrap())
                }
                _ => ClaudeAuth::ApiKey(text(&auth, "apiKey").unwrap()),
            };
            Built::Claude(ClaudeProvider::new(auth, Some(&model), http, env))
        }
        "openai" => {
            let auth = match text(&auth, "mode") {
                Some(_) => OpenAiProviderAuth::ChatGptSubscription(ChatGptSubscriptionAuth {
                    access_token: text(&auth, "accessToken"),
                    account_id: text(&auth, "accountId"),
                    auth_file: text(&auth, "authFile").map(|file| file.replace("{WORK}", work)),
                    account_listed_model: auth
                        .get("accountListedModel")
                        .map(|v| *v == Value::Bool(true)),
                }),
                None => OpenAiProviderAuth::from(key.as_str()),
            };
            Built::OpenAi(OpenAiProvider::new(auth, &model, &base, "OpenAI", deps)?)
        }
        "ollama" => Built::Ollama(OllamaProvider::new(&model, &base, http)),
        "gemini" => Built::OpenAi(gemini::new(&key, &model, &base, deps)?),
        "deepseek" => Built::OpenAi(deepseek::new(&key, &model, &base, deps)?),
        "kimi" => Built::OpenAi(kimi::new(&key, &model, &base, deps)?),
        "minimax" => {
            let provider = minimax::new(&key, &model, &base, deps)?;
            provider.set_disable_thinking(input.get("disableThinking").is_some());
            Built::OpenAi(provider)
        }
        "groq" => Built::OpenAi(groq::new(&key, &model, &base, deps)?),
        "mistral" => Built::OpenAi(mistral::new(&key, &model, &base, deps)?),
        "together" => Built::OpenAi(together::new(&key, &model, &base, deps)?),
        "fireworks" => Built::OpenAi(fireworks::new(&key, &model, &base, deps)?),
        "openrouter" => Built::OpenAi(openrouter::new(&key, &model, &base, deps)?),
        "opencode" => Built::OpenAi(opencode::new(
            &key,
            &model,
            &base,
            "OpenCode (Zen/Go)",
            deps,
        )?),
        "qwen" => Built::OpenAi(qwen::new(&key, &model, &base, deps)?),
        other => panic!("vendor {other}"),
    })
}

async fn call(
    built: Rc<Built>,
    input: Value,
    chunks: Rc<RefCell<Vec<Value>>>,
    backoffs: Rc<RefCell<Vec<Value>>>,
) -> Result<Value, AppError> {
    let input = &input;
    let provider = built.provider();
    let method = text(input, "method").unwrap();
    match method.as_str() {
        "healthCheck" => Ok(match provider.health_check() {
            Some(check) => Value::Bool(check.await?),
            None => Value::Undefined,
        }),
        "listModels" => Ok(match provider.list_models() {
            Some(models) => Value::Array(models.await?.iter().map(|m| m.as_str().into()).collect()),
            None => Value::Undefined,
        }),
        "listServedModels" => Ok(match provider.list_served_models() {
            Some(models) => Value::Array(models.await?.into_iter().map(served).collect()),
            None => Value::Undefined,
        }),
        _ => {
            let system = js(input, "system");
            let messages = list(input, "messages").iter().map(message).collect();
            let tools = list(input, "tools").iter().map(tool).collect();
            let given = input.get("options").unwrap();
            let controller = Rc::new(AbortController::new());
            if given.get("preAborted").is_some() {
                controller.abort(AbortReason::Aborted);
            }
            if let Some(ms) = given.get("abortAfterMs").and_then(Value::as_number) {
                let controller = controller.clone();
                drop(sb_rt::start(async move {
                    sb_rt::sleep(ms).await;
                    controller.abort(AbortReason::Aborted);
                }));
            }
            let signal = match given.get("timeoutMs").and_then(Value::as_number) {
                Some(ms) => AbortSignal::timeout(ms).unwrap(),
                None => controller.signal().clone(),
            };
            let abort_on_text = given.get("abortOnText").is_some();
            let options = ProviderCallOptions {
                hooks: ProviderCallHooks {
                    on_backoff: Some(Rc::new(move |info| {
                        backoffs.borrow_mut().push(obj(vec![
                            ("status", sb_replay::number(info.status)),
                            ("delayMs", sb_replay::number(info.delay_ms.round())),
                        ]));
                    })),
                },
                max_tokens: given.get("maxTokens").and_then(Value::as_number),
                response_schema: given.get("responseSchema").map(|s| ResponseSchema {
                    name: text(s, "name").unwrap(),
                    schema: record(s, "schema"),
                }),
                signal: Some(signal.clone()),
                ..ProviderCallOptions::default()
            };
            let reply = if method == "chat" {
                provider
                    .chat(&system, messages, tools, Some(options))
                    .await?
            } else {
                let on_chunk: StreamCallback = Rc::new(move |c: JsString| {
                    if abort_on_text && !c.is_empty() {
                        controller.abort(AbortReason::Aborted);
                    }
                    chunks.borrow_mut().push(Value::String(c));
                });
                built
                    .streaming()
                    .unwrap()
                    .chat_stream(&system, messages, tools, on_chunk, Some(options))
                    .await?
            };
            Ok(response(reply))
        }
    }
}

/// An error's text holds whole characters in the port: half of one is U+FFFD.
fn whole_characters(value: &Value) -> Value {
    match value {
        Value::String(s) => s.to_string_lossy().as_str().into(),
        Value::Array(items) => Value::Array(items.iter().map(whole_characters).collect()),
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| (k.clone(), whole_characters(v)))
            .collect::<Object>()
            .into(),
        _ => value.clone(),
    }
}

/// NaN and -0 as `JSON.stringify` prints them.
fn as_json(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(as_json).collect()),
        Value::Object(o) if o.get("$js").is_some() => match text(value, "$js").as_deref() {
            Some("-0") => Value::Number(0.0),
            _ => Value::Null,
        },
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| (k.clone(), as_json(v)))
            .collect::<Object>()
            .into(),
        _ => value.clone(),
    }
}

// ─── replay ──────────────────────────────────────────────────────────────────

/// Version 4 ids differ from run to run.
fn mask_uuids(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let is_uuid = |at: usize| {
        chars.get(at..at + 36).is_some_and(|w| {
            w.iter().enumerate().all(|(i, c)| match i {
                8 | 13 | 18 | 23 => *c == '-',
                _ => c.is_ascii_digit() || ('a'..='f').contains(c),
            }) && w[14] == '4'
        })
    };
    let mut out = String::new();
    let mut at = 0;
    while at < chars.len() {
        if is_uuid(at) {
            out.push_str("{UUID}");
            at += 36;
        } else {
            out.push(chars[at]);
            at += 1;
        }
    }
    out
}

/// `last_refresh` of an auth file that was written again.
fn mask_refresh(content: &str) -> String {
    let field = "\"last_refresh\": \"";
    match content.split_once(field) {
        Some((before, rest)) => {
            let (time, after) = rest.split_once('"').unwrap();
            assert!(time.starts_with("20") && time.ends_with('Z'), "{time}");
            format!("{before}{field}{{NOW}}\"{after}")
        }
        None => content.to_owned(),
    }
}

/// What a call came to: `ok`, with `undefined` as null, or `err`.
fn parted(outcome: Result<Value, AppError>) -> (Value, Value) {
    match outcome {
        Ok(Value::Undefined) => (Value::Null, Value::Undefined),
        Ok(value) => (value, Value::Undefined),
        Err(error) => (
            Value::Undefined,
            obj(vec![
                ("name", error.name.as_str().into()),
                ("message", error.message.as_str().into()),
            ]),
        ),
    }
}

fn logged(mark: &str) -> Vec<Value> {
    let all = sb_log::logger::get_log_ring_buffer();
    let from = all
        .iter()
        .rposition(|e| e.message.to_string_lossy() == mark)
        .map_or(0, |i| i + 1);
    all[from..]
        .iter()
        .map(|entry| {
            let meta = entry.meta.clone().map_or(Value::Null, |mut m| {
                m.remove("service");
                if m.is_empty() {
                    Value::Null
                } else {
                    Value::Object(m)
                }
            });
            Value::Array(vec![
                format!("{:?}", entry.level).to_lowercase().as_str().into(),
                Value::String(entry.message.clone()),
                meta,
            ])
        })
        .collect()
}

/// Which part of the cases this process plays.
const PART: &str = "W3_PRV2_PART";
/// A case waits the recorded backoffs and silences out, so the parts run side by side: each in a
/// process of its own, for the log a case is judged by is the process's.
const PARTS: usize = 8;

#[test]
fn recorded_cases_replay_equal() {
    if std::env::var_os(PART).is_none() {
        return replay_in_parts();
    }
    // `checks.json` 1227 nests 1500 arrays, and `normal` below recurses once per level: more,
    // unoptimized, than a test thread's 2 MiB holds with Windows' frames.
    std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(replay_recorded_cases)
        .unwrap()
        .join()
        .unwrap();
}

fn replay_in_parts() {
    let this = std::env::current_exe().unwrap();
    let parts: Vec<_> = (0..PARTS)
        .map(|part| {
            let mut child = std::process::Command::new(&this);
            child
                .args(["--exact", "recorded_cases_replay_equal", "--nocapture"])
                .env(PART, part.to_string());
            std::thread::spawn(move || child.output().unwrap())
        })
        .collect();
    let failed: Vec<String> = parts
        .into_iter()
        .map(|part| part.join().unwrap())
        // A part that ran no test at all has not passed.
        .filter(|out| {
            !out.status.success() || !String::from_utf8_lossy(&out.stdout).contains("1 passed")
        })
        .map(|out| {
            let text = [out.stdout, out.stderr].concat();
            String::from_utf8_lossy(&text).into_owned()
        })
        .collect();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

fn replay_recorded_cases() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-providers/W3-PRV2");
    let temp = sb_replay::TempDir::new().unwrap();
    let home = temp.path();
    sb_log::create_logger("debug", &temp.join("replay.log")).unwrap();
    let part: usize = std::env::var(PART).unwrap().parse().unwrap();
    let mut failures = Vec::new();
    let mut played = 0;
    for file in ["cases.json", "heldout.json", "checks.json"] {
        let content = sb_replay::read_to_string(dir.join(file)).unwrap();
        let fixture = json::parse(&content).unwrap();
        let cases = list(&fixture, "cases").to_vec();
        assert!(!cases.is_empty());
        played += cases.len();
        let home = home.clone();
        let failed = run(async move {
            let sink = Sink::start(Box::new(|_| None)).unwrap();
            let origin = sink.origin();
            let mut failed = Vec::new();
            for (n, case) in cases.iter().enumerate().skip(part).step_by(PARTS) {
                if let Some(wrong) = replay(case, n, file, &sink, &origin, &home).await {
                    failed.push(wrong);
                }
            }
            failed
        })
        .unwrap();
        failures.extend(failed);
    }
    assert!(played >= 2137, "only {played} cases were played");
    let shown = failures
        .iter()
        .take(std::env::var("SHOW").map_or(8, |n| n.parse().unwrap()))
        .cloned()
        .collect::<Vec<_>>()
        .join("\n\n");
    assert!(
        failures.is_empty(),
        "{} cases differ\n{shown}",
        failures.len()
    );
}

async fn replay(
    case: &Value,
    n: usize,
    file: &str,
    sink: &Sink,
    origin: &str,
    home: &str,
) -> Option<String> {
    let name = text(case, "name").unwrap();
    let input = case.get("in").unwrap();
    let work = home.to_owned();
    let mut env: Env = [
        ("HOME", work.clone()),
        ("CODEX_HOME", work.clone()),
        ("ANTHROPIC_BASE_URL", format!("{origin}/")),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.trim_end_matches('/').to_owned()))
    .collect();
    let here = |v: &Value| {
        let text = v.as_str().unwrap().to_string_lossy();
        text.replace("{WORK}", &work).replace("{ORIGIN}", origin)
    };
    env.extend(
        record(input, "env")
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), here(v))),
    );
    let files: Vec<(String, PathBuf)> = record(input, "files")
        .iter()
        .map(|(name, content)| {
            let at = PathBuf::from(&work).join(name.to_string_lossy());
            fs::write(&at, here(content)).unwrap();
            (name.to_string_lossy(), at)
        })
        .collect();
    sink.reset(script(list(input, "replies").to_vec()));
    let seed = input.get("random").and_then(Value::as_number).unwrap() as u32;
    let http: Http = Rc::new(Local {
        origin: origin.to_owned(),
        random: Cell::new(seed),
    });
    let mark = format!("case {file} {n}");
    sb_log::get_logger()
        .unwrap()
        .info(mark.as_str(), None)
        .unwrap();
    let chunks = Rc::new(RefCell::new(Vec::new()));
    let backoffs = Rc::new(RefCell::new(Vec::new()));
    let (outcome, shown, provider_name) = match build(input, &work, origin, http, &env) {
        Ok(built) => {
            let built = Rc::new(built);
            let once = || async {
                let made = call(
                    built.clone(),
                    input.clone(),
                    chunks.clone(),
                    backoffs.clone(),
                );
                match text(input, "chatId") {
                    Some(id) => with_chat_scope(&id, || sb_rt::start(made)).await,
                    None => made.await,
                }
            };
            let mut outcome = once().await;
            if input.get("again").is_some() {
                let (ok, err) = parted(outcome);
                let (ok_again, err_again) = parted(once().await);
                outcome = Ok(Value::Array(vec![
                    obj(vec![("ok", ok), ("err", err)]),
                    obj(vec![("ok", ok_again), ("err", err_again)]),
                ]));
            }
            let provider = built.provider();
            (
                outcome,
                capabilities(provider.capabilities()),
                provider.name(),
            )
        }
        Err(error) => (Err(error), Value::Undefined, String::new()),
    };
    let host = origin.strip_prefix("http://").unwrap();
    let requests = sink
        .take()
        .into_iter()
        .map(|r| {
            let headers = r
                .headers
                .into_iter()
                .map(|(k, v)| {
                    // The recording was made on Linux x64.
                    let v = match k.as_str() {
                        "x-stainless-os" => "Linux".to_owned(),
                        "x-stainless-arch" => "x64".to_owned(),
                        _ => v,
                    };
                    Value::Array(vec![k.as_str().into(), v.as_str().into()])
                })
                .collect();
            obj(vec![
                ("method", r.method.as_str().into()),
                ("target", r.target.as_str().into()),
                ("headers", Value::Array(headers)),
                ("body", String::from_utf8_lossy(&r.body).as_ref().into()),
            ])
        })
        .collect();
    let (ok, err) = parted(outcome);
    let left: Vec<(&str, Value)> = files
        .iter()
        .filter_map(|(name, at)| {
            let content = fs::read_to_string(at).ok()?;
            fs::remove_file(at).unwrap();
            Some((name.as_str(), mask_refresh(&content).as_str().into()))
        })
        .collect();
    let left = if input.get("files").is_some() {
        obj(left)
    } else {
        Value::Undefined
    };
    let actual = obj(vec![
        ("requests", Value::Array(requests)),
        ("ok", ok),
        ("err", err),
        ("files", left),
        ("chunks", Value::Array(chunks.take())),
        ("logs", Value::Array(logged(&mark))),
        ("backoffs", Value::Array(backoffs.take())),
        ("capabilities", shown),
        ("providerName", provider_name.as_str().into()),
    ]);
    let mask = |v: &Value| {
        let mut text = json::stringify(&normal(v)).unwrap();
        // A Windows path has its backslashes doubled in JSON, and `path.join` writes one where
        // the cases, recorded elsewhere, have `/`.
        if cfg!(windows) {
            text = text
                .replace(&work.replace('\\', r"\\"), "{WORK}")
                .replace(r"{WORK}\\", "{WORK}/");
        }
        let text = text
            .replace(&work, "{WORK}")
            .replace(origin, "{ORIGIN}")
            .replace(host, "{HOST}");
        mask_uuids(&text)
    };
    let actual = mask(&actual);
    let parts = |text: &str| json::parse(text).unwrap();
    let actual = parts(&actual);
    let mut wrong = Vec::new();
    for key in [
        "requests",
        "ok",
        "err",
        "files",
        "chunks",
        "logs",
        "backoffs",
        "capabilities",
        "providerName",
    ] {
        let mut want = case.get(key).cloned();
        match key {
            "err" | "logs" => want = want.as_ref().map(whole_characters),
            "capabilities" => {
                if let Some(Value::Object(shown)) = &mut want
                    && let Some(Value::String(effort)) = shown.get("reasoningEffort")
                    && ReasoningEffort::parse(&effort.to_string_lossy()).is_none()
                {
                    // A word that is no effort of the port's type is sent and not shown.
                    shown.remove("reasoningEffort");
                }
            }
            _ => {}
        }
        let want = want.as_ref().map(normal);
        let got = actual.get(key).map(as_json);
        let got = match key {
            "err" | "logs" => got.as_ref().map(whole_characters),
            _ => got,
        };
        if want != got {
            let show = |v: &Option<Value>| {
                v.as_ref()
                    .and_then(|v| json::stringify(v).ok())
                    .unwrap_or_default()
            };
            let (want, got) = (show(&want), show(&got));
            let same = want
                .chars()
                .zip(got.chars())
                .take_while(|(a, b)| a == b)
                .count();
            let part = |s: &str| {
                s.chars()
                    .skip(same.saturating_sub(120))
                    .take(300)
                    .collect::<String>()
            };
            wrong.push(format!(
                " {key}\n  want {}\n  got  {}",
                part(&want),
                part(&got)
            ));
        }
    }
    (!wrong.is_empty()).then(|| format!("{file}: {name}\n{}", wrong.join("\n")))
}
