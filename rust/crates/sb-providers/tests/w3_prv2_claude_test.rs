//! `claude.test.ts`, `claude-backoff.test.ts`, `claude-output-limit.test.ts`,
//! `claude-prompt-cache.test.ts` and `claude-vision.test.ts`. A server on this machine stands where
//! the originals mock the SDK or stub `fetch`: what the SDK was called with is the request body.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::wire::*;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallHooks, ProviderCallOptions,
};
use sb_contracts::common::fetch_with_retry::BackoffInfo;
use sb_contracts::types::index::ImageSource;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::claude::{ClaudeAuth, ClaudeProvider, DEFAULT_CLAUDE_MODEL};
use sb_providers::agents::providers::provider_error_status::http_status_of;

fn key() -> String {
    ["sk-ant", "-test"].concat()
}

fn provider_for(server: &Server, model: Option<&str>) -> ClaudeProvider {
    let env: Env = [("ANTHROPIC_BASE_URL".to_owned(), server.origin())]
        .into_iter()
        .collect();
    ClaudeProvider::new(ClaudeAuth::ApiKey(key()), model, server.http(), &env)
}

/// Keys sorted, as `toEqual` ignores their order.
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
    assert_eq!(
        json::stringify(&normal(actual)).unwrap(),
        json::stringify(&normal(&json::parse(expected).unwrap())).unwrap()
    );
}

fn items(v: &Value) -> &[Value] {
    match v {
        Value::Array(a) => a,
        other => panic!("not an array: {other:?}"),
    }
}

fn get<'a>(v: &'a Value, k: &str) -> &'a Value {
    v.get(k).unwrap_or_else(|| panic!("no {k}"))
}

fn str_of(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}

fn number(v: &Value) -> f64 {
    v.as_number().unwrap()
}

fn message_body(content: &str, stop: &str, input: u32, output: u32) -> Reply {
    json_reply(
        200,
        &format!(
            r#"{{"content":{content},"stop_reason":"{stop}","usage":{{"input_tokens":{input},"output_tokens":{output}}}}}"#
        ),
    )
}

fn text_reply(text: &str) -> Reply {
    message_body(
        &format!(r#"[{{"type":"text","text":"{text}"}}]"#),
        "end_turn",
        50,
        10,
    )
}

/// `messageResponse()` / the `MESSAGE` of the originals.
fn message_response() -> Reply {
    message_body(r#"[{"type":"text","text":"ok"}]"#, "end_turn", 1, 1)
}

fn stream_response() -> Reply {
    let events = [
        r#"{"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude-sonnet-5","content":[],"stop_reason":null,"usage":{"input_tokens":1,"output_tokens":1}}}"#,
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ok"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}"#,
        r#"{"type":"message_stop"}"#,
    ];
    let pieces: Vec<String> = events
        .iter()
        .map(|data| {
            let parsed = json::parse(data).unwrap();
            format!("event: {}\ndata: {data}\n\n", str_of(get(&parsed, "type")))
        })
        .collect();
    let pieces: Vec<&str> = pieces.iter().map(String::as_str).collect();
    sse(&pieces)
}

fn user(text: &str) -> ConversationMessage {
    ConversationMessage::User(UserMessage {
        content: UserContent::Text(text.into()),
    })
}

fn blocks(content: Vec<MessageContent>) -> ConversationMessage {
    ConversationMessage::User(UserMessage {
        content: UserContent::Blocks(content),
    })
}

fn assistant(content: &str, tool_calls: Option<Vec<ToolCall>>) -> ConversationMessage {
    ConversationMessage::Assistant(AssistantMessage {
        content: content.into(),
        tool_calls,
        stop_reason: None,
    })
}

fn call(id: &str, name: &str, input: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: name.to_owned(),
        input: json::parse(input)
            .unwrap()
            .as_object()
            .cloned()
            .unwrap()
            .into(),
        provider_metadata: None,
    }
}

fn tool(name: &str, description: &str, schema: &str) -> ToolDefinition {
    ToolDefinition {
        name: name.to_owned(),
        description: description.to_owned(),
        input_schema: json::parse(schema).unwrap().as_object().cloned().unwrap(),
    }
}

fn text_block(text: &str) -> MessageContent {
    MessageContent::Text { text: text.into() }
}

fn tool_result(id: &str, content: &str, is_error: Option<bool>) -> MessageContent {
    MessageContent::ToolResult {
        tool_use_id: id.into(),
        content: content.into(),
        is_error,
    }
}

async fn chat(
    provider: &ClaudeProvider,
    system: &str,
    messages: Vec<ConversationMessage>,
    tools: Vec<ToolDefinition>,
    options: Option<ProviderCallOptions>,
) -> Result<ProviderResponse, AppError> {
    provider
        .chat(&JsString::from(system), messages, tools, options)
        .await
}

async fn chat_stream(
    provider: &ClaudeProvider,
    system: &str,
    messages: Vec<ConversationMessage>,
    tools: Vec<ToolDefinition>,
    options: Option<ProviderCallOptions>,
) -> (Result<ProviderResponse, AppError>, String) {
    let chunks = Rc::new(RefCell::new(String::new()));
    let seen = chunks.clone();
    let on_chunk: StreamCallback =
        Rc::new(move |c: JsString| seen.borrow_mut().push_str(&c.to_string_lossy()));
    let result = provider
        .chat_stream(&JsString::from(system), messages, tools, on_chunk, options)
        .await;
    let text = chunks.borrow().clone();
    (result, text)
}

/// The one body the server was sent.
#[track_caller]
fn only_body(server: &Server) -> Value {
    let mut bodies = server.bodies();
    assert_eq!(bodies.len(), 1);
    bodies.remove(0)
}

fn usage(input: f64, output: f64) -> TokenUsage {
    TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: input + output,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
        cache_read_field: None,
    }
}

// ─── claude.test.ts ──────────────────────────────────────────────────────────

#[test]
fn simple_text_response() {
    run(|| async {
        let server = Server::new(vec![message_body(
            r#"[{"type":"text","text":"Hello!"}]"#,
            "end_turn",
            100,
            50,
        )]);
        let provider = provider_for(&server, None);
        let result = chat(&provider, "system prompt", vec![user("Hi")], vec![], None)
            .await
            .unwrap();
        assert_eq!(result.text.to_string_lossy(), "Hello!");
        assert!(result.tool_calls.is_empty());
        assert_eq!(result.stop_reason.as_str(), "end_turn");
    });
}

#[test]
fn extracts_tool_calls() {
    run(|| async {
        let server = Server::new(vec![message_body(
            r#"[{"type":"text","text":"Let me read that file."},{"type":"tool_use","id":"toolu_01","name":"file_read","input":{"path":"Assets/test.cs"}}]"#,
            "tool_use",
            200,
            80,
        )]);
        let provider = provider_for(&server, None);
        let result = chat(
            &provider,
            "system",
            vec![user("Read the file")],
            vec![tool("file_read", "Read a file", r#"{"type":"object"}"#)],
            None,
        )
        .await
        .unwrap();
        assert_eq!(result.text.to_string_lossy(), "Let me read that file.");
        assert_eq!(
            result.tool_calls,
            vec![call(
                "toolu_01",
                "file_read",
                r#"{"path":"Assets/test.cs"}"#
            )]
        );
        assert_eq!(result.stop_reason.as_str(), "tool_use");
    });
}

#[test]
fn empty_tools_are_left_out_and_sdk_retries_are_off() {
    run(|| async {
        let server = Server::new(vec![text_reply("OK")]);
        let provider = provider_for(&server, None);
        chat(&provider, "system", vec![user("Hi")], vec![], None)
            .await
            .unwrap();
        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        let body = json::parse(&String::from_utf8_lossy(&requests[0].body)).unwrap();
        assert!(body.get("tools").is_none());
        assert!(
            requests[0]
                .headers
                .iter()
                .any(|(k, v)| k == "x-stainless-retry-count" && v == "0")
        );

        // `maxRetries: 0`: only the project's policy retries, 1 + 2 attempts, not 3 x 3.
        let limited = Server::new(vec![rate_limited()]);
        let provider = provider_for(&limited, None);
        assert!(
            chat(&provider, "system", vec![user("Hi")], vec![], None)
                .await
                .is_err()
        );
        assert_eq!(limited.requests().len(), 3);
    });
}

#[test]
fn maps_stop_reasons() {
    run(|| async {
        let cases = ["end_turn", "tool_use", "max_tokens"];
        let server = Server::new(
            cases
                .iter()
                .map(|r| message_body(r#"[{"type":"text","text":"test"}]"#, r, 10, 10))
                .collect(),
        );
        let provider = provider_for(&server, None);
        for expected in cases {
            let result = chat(&provider, "sys", vec![user("x")], vec![], None)
                .await
                .unwrap();
            assert_eq!(result.stop_reason.as_str(), expected);
        }
    });
}

#[test]
fn tracks_usage() {
    run(|| async {
        let server = Server::new(vec![message_body(
            r#"[{"type":"text","text":"Hello!"}]"#,
            "end_turn",
            100,
            50,
        )]);
        let provider = provider_for(&server, None);
        let result = chat(&provider, "system", vec![user("Hi")], vec![], None)
            .await
            .unwrap();
        assert_eq!(result.usage, Some(usage(100.0, 50.0)));
    });
}

#[test]
fn builds_user_messages() {
    run(|| async {
        let server = Server::new(vec![text_reply("OK")]);
        let provider = provider_for(&server, None);
        chat(
            &provider,
            "system",
            vec![
                user("Hello there"),
                assistant("Hi!", None),
                user("How are you?"),
            ],
            vec![],
            None,
        )
        .await
        .unwrap();
        assert_json(
            get(&only_body(&server), "messages"),
            r#"[{"role":"user","content":"Hello there"},{"role":"assistant","content":"Hi!"},{"role":"user","content":"How are you?"}]"#,
        );
    });
}

#[test]
fn builds_tool_result_blocks() {
    run(|| async {
        let server = Server::new(vec![text_reply("OK")]);
        let provider = provider_for(&server, None);
        chat(
            &provider,
            "system",
            vec![
                assistant(
                    "",
                    Some(vec![call("tc_1", "file_read", r#"{"path":"a.cs"}"#)]),
                ),
                blocks(vec![tool_result("tc_1", "file contents here", Some(false))]),
            ],
            vec![],
            None,
        )
        .await
        .unwrap();
        let body = only_body(&server);
        assert_json(
            &items(get(&body, "messages"))[1],
            r#"{"role":"user","content":[{"type":"tool_result","tool_use_id":"tc_1","content":"file contents here","is_error":false}]}"#,
        );
    });
}

#[test]
fn builds_assistant_tool_use_blocks() {
    run(|| async {
        let server = Server::new(vec![text_reply("OK")]);
        let provider = provider_for(&server, None);
        chat(
            &provider,
            "system",
            vec![assistant(
                "Let me check.",
                Some(vec![call("tc_1", "file_read", r#"{"path":"test.cs"}"#)]),
            )],
            vec![],
            None,
        )
        .await
        .unwrap();
        let body = only_body(&server);
        assert_json(
            &items(get(&body, "messages"))[0],
            r#"{"role":"assistant","content":[{"type":"text","text":"Let me check."},{"type":"tool_use","id":"tc_1","name":"file_read","input":{"path":"test.cs"}}]}"#,
        );
    });
}

/// The mocked client of the original has no `models.list`: the offline path.
async fn offline_models() -> Vec<String> {
    let server = Server::new(vec![json_reply(404, "{}")]);
    let provider = provider_for(&server, None);
    provider.list_models().unwrap().await.unwrap()
}

#[test]
fn default_model_is_in_the_offline_list() {
    run(|| async {
        assert!(
            offline_models()
                .await
                .contains(&DEFAULT_CLAUDE_MODEL.to_owned())
        );
    });
}

/// Every `.rs` file under `dir`.
fn sources(dir: &std::path::Path, into: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, into);
        } else if path.extension().is_some_and(|e| e == "rs") {
            into.push(path);
        }
    }
}

#[test]
fn default_call_sites_hardcode_only_listed_ids() {
    run(|| async {
        let known = offline_models().await;
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        for entry in std::fs::read_dir(crates).unwrap() {
            let src = entry.unwrap().path().join("src");
            if src.is_dir() {
                sources(&src, &mut files);
            }
        }
        let mut seen = 0;
        for file in files {
            // The provider names the ids it has retired, its catalogue every id it prices.
            if file.ends_with("providers/claude/mod.rs")
                || file.ends_with("providers/claude_model_catalog.rs")
            {
                continue;
            }
            let source = std::fs::read_to_string(&file).unwrap();
            // /"(claude-(?:opus|sonnet|haiku)[a-z0-9.-]*)"/g
            for (at, _) in source.match_indices("\"claude-") {
                let rest = source.get(at + 1..).unwrap();
                let Some(id) = rest.split_once('"').map(|(id, _)| id) else {
                    continue;
                };
                let family = ["claude-opus", "claude-sonnet", "claude-haiku"]
                    .iter()
                    .any(|f| id.starts_with(f));
                let legal = id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-');
                if family && legal {
                    seen += 1;
                    assert!(
                        known.iter().any(|k| k == id),
                        "{} hardcodes {id}",
                        file.display()
                    );
                }
            }
        }
        assert!(seen >= 10, "only {seen} ids were found");
    });
}

// ─── claude-backoff.test.ts ──────────────────────────────────────────────────

/// A 429 whose Retry-After is 10 ms, so the test does not sleep.
fn rate_limited() -> Reply {
    with_header(
        json_reply(
            429,
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"Number of requests has exceeded your rate limit"}}"#,
        ),
        "retry-after",
        "0.01",
    )
}

type Backoffs = Rc<RefCell<Vec<BackoffInfo>>>;

fn with_backoffs() -> (Backoffs, ProviderCallOptions) {
    let seen = Backoffs::default();
    let into = seen.clone();
    let options = ProviderCallOptions {
        hooks: ProviderCallHooks {
            on_backoff: Some(Rc::new(move |info| into.borrow_mut().push(info))),
        },
        ..ProviderCallOptions::default()
    };
    (seen, options)
}

#[test]
fn chat_reports_one_backoff_then_succeeds() {
    run(|| async {
        let server = Server::new(vec![rate_limited(), message_response()]);
        let (backoffs, options) = with_backoffs();
        let provider = provider_for(&server, None);
        let response = chat(&provider, "sys", vec![user("hi")], vec![], Some(options))
            .await
            .unwrap();
        assert_eq!(response.text.to_string_lossy(), "ok");
        assert_eq!(server.requests().len(), 2);
        let backoffs = backoffs.borrow();
        assert_eq!(backoffs.len(), 1);
        assert_eq!((backoffs[0].status, backoffs[0].delay_ms), (429.0, 10.0));
    });
}

#[test]
fn chat_stream_reports_the_backoff() {
    run(|| async {
        let server = Server::new(vec![rate_limited(), stream_response()]);
        let (backoffs, options) = with_backoffs();
        let provider = provider_for(&server, None);
        let (response, chunks) =
            chat_stream(&provider, "sys", vec![user("hi")], vec![], Some(options)).await;
        assert_eq!(response.unwrap().text.to_string_lossy(), "ok");
        assert_eq!(chunks, "ok");
        assert_eq!(server.requests().len(), 2);
        assert!(
            backoffs
                .borrow()
                .iter()
                .any(|b| b.status == 429.0 && b.delay_ms == 10.0)
        );
    });
}

#[test]
fn persistent_429_makes_three_attempts() {
    run(|| async {
        let server = Server::new(vec![rate_limited()]);
        let (backoffs, options) = with_backoffs();
        let provider = provider_for(&server, None);
        let failure = chat(&provider, "sys", vec![user("hi")], vec![], Some(options))
            .await
            .unwrap_err();
        assert_eq!(server.requests().len(), 3);
        assert_eq!(backoffs.borrow().len(), 2);
        // The SDK's `APIError` with its `status`: here the message states it.
        assert!(failure.message.starts_with("429 {"), "{}", failure.message);
        assert_eq!(http_status_of(None, &failure.message).unwrap(), Some(429.0));
    });
}

#[test]
fn retries_529_but_not_400() {
    run(|| async {
        let overloaded = json_reply(
            529,
            r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
        );
        let server = Server::new(vec![overloaded, message_response()]);
        let (backoffs, options) = with_backoffs();
        let provider = provider_for(&server, None);
        let response = chat(&provider, "sys", vec![user("hi")], vec![], Some(options))
            .await
            .unwrap();
        assert_eq!(response.text.to_string_lossy(), "ok");
        assert!(backoffs.borrow().iter().any(|b| b.status == 529.0));

        let bad = Server::new(vec![json_reply(
            400,
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"bad"}}"#,
        )]);
        let provider = provider_for(&bad, None);
        let failure = chat(&provider, "sys", vec![user("hi")], vec![], None)
            .await
            .unwrap_err();
        assert_eq!(bad.requests().len(), 1);
        assert_eq!(http_status_of(None, &failure.message).unwrap(), Some(400.0));
    });
}

// ─── claude-output-limit.test.ts ─────────────────────────────────────────────

#[track_caller]
fn sent_cap(server: &Server) -> f64 {
    number(get(&only_body(server), "max_tokens"))
}

#[test]
fn streams_with_the_models_cap() {
    run(|| async {
        for (model, cap) in [
            (None, 128_000.0),
            (Some("claude-opus-5"), 128_000.0),
            (Some("claude-haiku-4-5"), 64_000.0),
            (Some("claude-haiku-4-5-20251001"), 64_000.0),
            (Some("claude-unlisted-9"), 8_192.0),
        ] {
            let server = Server::new(vec![stream_response()]);
            let provider = provider_for(&server, model);
            assert_eq!(provider.capabilities().max_tokens, cap, "{model:?}");
            chat_stream(&provider, "sys", vec![user("hi")], vec![], None)
                .await
                .0
                .unwrap();
            assert_eq!(sent_cap(&server), cap, "{model:?}");
        }
    });
}

#[test]
fn answers_without_streaming_under_the_sdk_limit() {
    run(|| async {
        for (model, cap) in [
            (None, 21_333.0),
            (Some("claude-haiku-4-5"), 21_333.0),
            (Some("claude-unlisted-9"), 8_192.0),
        ] {
            let server = Server::new(vec![message_response()]);
            let provider = provider_for(&server, model);
            let response = chat(&provider, "sys", vec![user("hi")], vec![], None)
                .await
                .unwrap();
            assert_eq!(response.text.to_string_lossy(), "ok");
            assert_eq!(sent_cap(&server), cap, "{model:?}");
        }
    });
}

#[test]
fn a_callers_smaller_cap_is_honoured() {
    run(|| async {
        let capped = || ProviderCallOptions {
            max_tokens: Some(500.0),
            ..ProviderCallOptions::default()
        };
        let server = Server::new(vec![message_response()]);
        chat(
            &provider_for(&server, None),
            "sys",
            vec![user("hi")],
            vec![],
            Some(capped()),
        )
        .await
        .unwrap();
        assert_eq!(sent_cap(&server), 500.0);

        let server = Server::new(vec![stream_response()]);
        chat_stream(
            &provider_for(&server, None),
            "sys",
            vec![user("hi")],
            vec![],
            Some(capped()),
        )
        .await
        .0
        .unwrap();
        assert_eq!(sent_cap(&server), 500.0);
    });
}

// ─── claude-prompt-cache.test.ts ─────────────────────────────────────────────

const EPHEMERAL: &str = r#"{"type":"ephemeral"}"#;

fn plain_tool(name: &str) -> ToolDefinition {
    tool(
        name,
        &format!("does {name}"),
        r#"{"type":"object","properties":{},"required":[]}"#,
    )
}

async fn request_for(system: &str, tools: Vec<ToolDefinition>) -> Value {
    let server = Server::new(vec![message_body(
        r#"[{"type":"text","text":"ok"}]"#,
        "end_turn",
        10,
        5,
    )]);
    let provider = provider_for(&server, None);
    chat(&provider, system, vec![user("hi")], tools, None)
        .await
        .unwrap();
    only_body(&server)
}

#[test]
fn system_prompt_is_cacheable() {
    run(|| async {
        let request = request_for("you are a helpful assistant", vec![]).await;
        assert_json(
            get(&request, "system"),
            r#"[{"type":"text","text":"you are a helpful assistant","cache_control":{"type":"ephemeral"}}]"#,
        );
    });
}

#[test]
fn one_breakpoint_on_the_last_tool() {
    run(|| async {
        let request = request_for(
            "sys",
            vec![plain_tool("read"), plain_tool("write"), plain_tool("bash")],
        )
        .await;
        let tools = items(get(&request, "tools"));
        assert_eq!(tools.len(), 3);
        assert!(tools[0].get("cache_control").is_none());
        assert!(tools[1].get("cache_control").is_none());
        assert_json(get(&tools[2], "cache_control"), EPHEMERAL);
    });
}

#[test]
fn stays_within_four_breakpoints() {
    run(|| async {
        let tools = (0..25).map(|i| plain_tool(&format!("t{i}"))).collect();
        let request = request_for("sys", tools).await;
        let marked = |key: &str| {
            items(get(&request, key))
                .iter()
                .filter(|v| v.get("cache_control").is_some())
                .count()
        };
        assert!(marked("tools") + marked("system") <= 4);
    });
}

#[test]
fn no_system_field_without_a_system_prompt() {
    run(|| async {
        let request = request_for("", vec![plain_tool("read")]).await;
        assert!(request.get("system").is_none());
        assert_json(
            get(&items(get(&request, "tools"))[0], "cache_control"),
            EPHEMERAL,
        );
    });
}

#[test]
fn no_tools_field_without_tools() {
    run(|| async {
        assert!(request_for("sys", vec![]).await.get("tools").is_none());
    });
}

#[test]
fn streaming_path_has_the_breakpoints() {
    run(|| async {
        let server = Server::new(vec![stream_response()]);
        let provider = provider_for(&server, None);
        chat_stream(
            &provider,
            "sys",
            vec![user("hi")],
            vec![plain_tool("read")],
            None,
        )
        .await
        .0
        .unwrap();
        let request = only_body(&server);
        for key in ["system", "tools"] {
            assert_json(
                get(&items(get(&request, key))[0], "cache_control"),
                EPHEMERAL,
            );
        }
    });
}

// ─── claude-vision.test.ts ───────────────────────────────────────────────────

/// What `buildMessages` made of `messages`, as the request holds it.
async fn built(messages: Vec<ConversationMessage>) -> Value {
    let server = Server::new(vec![message_body(
        r#"[{"type":"text","text":"I can see the image."}]"#,
        "end_turn",
        100,
        10,
    )]);
    let provider = provider_for(&server, None);
    chat(&provider, "sys", messages, vec![], None)
        .await
        .unwrap();
    get(&only_body(&server), "messages").clone()
}

#[test]
fn declares_vision() {
    run(|| async {
        let server = Server::new(vec![]);
        assert!(provider_for(&server, None).capabilities().vision);
    });
}

#[test]
fn converts_base64_image_blocks() {
    run(|| async {
        let messages = built(vec![blocks(vec![
            text_block("What is in this image?"),
            MessageContent::Image {
                source: ImageSource::Base64 {
                    media_type: "image/jpeg".to_owned(),
                    data: "dGVzdA==".to_owned(),
                },
            },
        ])])
        .await;
        assert_eq!(items(&messages).len(), 1);
        let first = &items(&messages)[0];
        assert_eq!(str_of(get(first, "role")), "user");
        let content = items(get(first, "content"));
        assert_eq!(content.len(), 2);
        assert_json(
            &content[0],
            r#"{"type":"text","text":"What is in this image?"}"#,
        );
        assert_eq!(str_of(get(&content[1], "type")), "image");
        let source = get(&content[1], "source");
        assert_eq!(str_of(get(source, "type")), "base64");
        assert_eq!(str_of(get(source, "media_type")), "image/jpeg");
        assert_eq!(str_of(get(source, "data")), "dGVzdA==");
    });
}

#[test]
fn converts_url_image_blocks() {
    run(|| async {
        let messages = built(vec![blocks(vec![
            text_block("Describe this"),
            MessageContent::Image {
                source: ImageSource::Url {
                    url: "https://example.com/img.png".to_owned(),
                },
            },
        ])])
        .await;
        let content = items(get(&items(&messages)[0], "content"));
        assert_eq!(str_of(get(&content[1], "type")), "image");
        let source = get(&content[1], "source");
        assert_eq!(str_of(get(source, "type")), "url");
        assert_eq!(str_of(get(source, "url")), "https://example.com/img.png");
    });
}

#[test]
fn mixed_blocks_put_tool_results_first() {
    run(|| async {
        let messages = built(vec![
            assistant("", Some(vec![call("tool-1", "screenshot", "{}")])),
            blocks(vec![
                text_block("Look at this"),
                MessageContent::Image {
                    source: ImageSource::Base64 {
                        media_type: "image/png".to_owned(),
                        data: "abc123".to_owned(),
                    },
                },
                tool_result("tool-1", "result data", None),
            ]),
        ])
        .await;
        assert_eq!(items(&messages).len(), 2);
        let content = items(get(&items(&messages)[1], "content"));
        let kinds: Vec<String> = content.iter().map(|b| str_of(get(b, "type"))).collect();
        assert_eq!(kinds, ["tool_result", "text", "image"]);
    });
}

// ─── `claude-subscription-auth.test.ts` ──────────────────────────────────────

/// The headers of one request made with `auth`, the ambient credentials set.
fn headers_sent(auth: ClaudeAuth) -> Vec<(String, String)> {
    let kept = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sent = kept.clone();
    run(|| async move {
        let server = Server::new(vec![message_response()]);
        let env: Env = [
            ("ANTHROPIC_BASE_URL".to_owned(), server.origin()),
            (
                "ANTHROPIC_API_KEY".to_owned(),
                ["sk-ant", "-ambient-env-key"].concat(),
            ),
            (
                "ANTHROPIC_AUTH_TOKEN".to_owned(),
                "ambient-env-bearer".to_owned(),
            ),
        ]
        .into_iter()
        .collect();
        let provider = ClaudeProvider::new(auth, None, server.http(), &env);
        chat(&provider, "sys", vec![user("hi")], Vec::new(), None)
            .await
            .unwrap();
        *sent.lock().unwrap() = server.requests()[0].headers.clone();
    });
    kept.lock().unwrap().clone()
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

#[test]
fn carry_the_oauth_beta_header_and_only_the_bearer_credential() {
    let token = ["sk-ant-oat01-", "subscription"].concat();
    let headers = headers_sent(ClaudeAuth::Subscription(token.clone()));
    assert_eq!(
        header(&headers, "authorization"),
        Some(format!("Bearer {token}").as_str())
    );
    assert!(
        header(&headers, "anthropic-beta")
            .unwrap_or_default()
            .contains("oauth-2025-04-20")
    );
    assert_eq!(header(&headers, "x-api-key"), None);
}

#[test]
fn api_key_requests_send_only_the_key_without_the_oauth_beta() {
    let key = ["sk-ant", "-api-key"].concat();
    let headers = headers_sent(ClaudeAuth::ApiKey(key.clone()));
    assert_eq!(header(&headers, "x-api-key"), Some(key.as_str()));
    assert_eq!(header(&headers, "authorization"), None);
    assert!(
        !header(&headers, "anthropic-beta")
            .unwrap_or_default()
            .contains("oauth-2025-04-20")
    );
}

// ─── `tool-pairing.test.ts`, the Claude adapter ──────────────────────────────

#[test]
fn claude_a_dangling_tool_use_gets_a_synthetic_is_error_tool_result() {
    run(|| async {
        let server = Server::new(vec![message_response()]);
        let provider = provider_for(&server, None);
        let read = |id: &str| call(id, "file_read", &format!(r#"{{"path":"{id}.cs"}}"#));
        // A dangling call: the run aborted before its result was recorded.
        let dangling = vec![
            user("read both"),
            assistant("", Some(vec![read("a"), read("b")])),
            blocks(vec![tool_result("a", "ok", None)]),
            user("and then?"),
        ];

        chat(&provider, "sys", dangling, Vec::new(), None)
            .await
            .unwrap();

        let body = server.bodies().remove(0);
        let answer = items(get(&items(get(&body, "messages"))[2], "content"));
        assert!(answer.iter().any(|block| {
            str_of(get(block, "type")) == "tool_result"
                && str_of(get(block, "tool_use_id")) == "b"
                && block.get("is_error") == Some(&Value::Bool(true))
        }));
    });
}
