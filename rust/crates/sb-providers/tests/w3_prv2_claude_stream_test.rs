//! `tool-call-ids.test.ts`, `reasoning-stream.test.ts`, `stream-liveness.test.ts`,
//! `model-catalog-contract.test.ts` and `mock-kimi-hook-stream.test.ts`.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::rc::Rc;

use common::wire::*;
use sb_config::presets::{PROVIDER_MODEL_OPTIONS, SYSTEM_PRESETS, SystemPreset};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_log::runtime_paths::Env;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::multi::delegation::tier_resolution::parse_tier_spec;
use sb_providers::agents::providers::claude::{ClaudeAuth, ClaudeProvider};
use sb_providers::agents::providers::fallback_chain::{
    ChainAttemptMeta, FallbackChainOptions, FallbackChainProvider,
};
use sb_providers::agents::providers::http::Http;
use sb_providers::agents::providers::model_intelligence::hardcoded_models;
use sb_providers::agents::providers::ollama::OllamaProvider;
use sb_providers::agents::providers::openai::{OpenAiProvider, ProviderDeps};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::{gemini, kimi, mistral};
use sb_rt::{Task, sleep, start, use_virtual_time};

fn claude(http: Http, base: Option<String>) -> ClaudeProvider {
    let env: Env = base
        .into_iter()
        .map(|url| ("ANTHROPIC_BASE_URL".to_owned(), url))
        .collect();
    let key = ["sk-ant", "-test"].concat();
    ClaudeProvider::new(ClaudeAuth::ApiKey(key), None, http, &env)
}

fn openai_key() -> String {
    ["sk", "-test"].concat()
}

fn user(text: &str) -> ConversationMessage {
    ConversationMessage::User(UserMessage {
        content: UserContent::Text(text.into()),
    })
}

async fn stream(
    provider: &dyn IStreamingProvider,
    text: &str,
) -> (Result<ProviderResponse, AppError>, Vec<String>) {
    let chunks = Rc::new(RefCell::new(Vec::new()));
    let seen = chunks.clone();
    let on_chunk: StreamCallback =
        Rc::new(move |c: JsString| seen.borrow_mut().push(c.to_string_lossy()));
    let result = provider
        .chat_stream(
            &JsString::from("system"),
            vec![user(text)],
            vec![],
            on_chunk,
            None,
        )
        .await;
    let chunks = chunks.borrow().clone();
    (result, chunks)
}

fn items(v: &Value) -> &[Value] {
    match v {
        Value::Array(a) => a,
        _ => &[],
    }
}

fn str_of(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}

// ─── tool-call-ids.test.ts ───────────────────────────────────────────────────

fn foreign() -> Vec<ConversationMessage> {
    let call = |id: &str, path: &str| ToolCall {
        id: id.into(),
        name: "file_read".to_owned().into(),
        input: json::parse(&format!(r#"{{"path":"{path}"}}"#))
            .unwrap()
            .as_object()
            .cloned()
            .unwrap()
            .into(),
        provider_metadata: None,
    };
    let result = |id: &str, content: &str| MessageContent::ToolResult {
        tool_use_id: id.into(),
        content: content.into(),
        is_error: None,
    };
    vec![
        user("read both"),
        ConversationMessage::Assistant(AssistantMessage {
            content: "".into(),
            tool_calls: Some(vec![
                call("functions.read_file:0", "a.cs"),
                call("functions.read_file:1", "b.cs"),
            ]),
            stop_reason: None,
        }),
        ConversationMessage::User(UserMessage {
            content: UserContent::Blocks(vec![
                result("functions.read_file:0", "A"),
                result("functions.read_file:1", "B"),
            ]),
        }),
    ]
}

#[test]
fn claude_maps_foreign_tool_ids() {
    run(|| async {
        let server = Server::new(vec![json_reply(
            200,
            r#"{"content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#,
        )]);
        claude(server.http(), Some(server.origin()))
            .chat(&JsString::from("sys"), foreign(), vec![], None)
            .await
            .unwrap();
        let body = server.bodies().remove(0);
        let sent = items(body.get("messages").unwrap());
        let ids = |at: usize, kind: &str, key: &str| -> Vec<String> {
            items(sent[at].get("content").unwrap())
                .iter()
                .filter(|b| str_of(b.get("type").unwrap()) == kind)
                .map(|b| str_of(b.get(key).unwrap()))
                .collect()
        };
        let use_ids = ids(1, "tool_use", "id");
        for id in &use_ids {
            assert!(
                !id.is_empty()
                    && id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
                "{id}"
            );
        }
        assert_eq!(use_ids.iter().collect::<HashSet<_>>().len(), 2);
        assert_eq!(ids(2, "tool_result", "tool_use_id"), use_ids);
    });
}

#[test]
fn mistral_maps_foreign_tool_ids() {
    run(|| async {
        let server = Server::new(vec![json_reply(
            200,
            r#"{"choices":[{"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#,
        )]);
        let provider = mistral::new(
            "k",
            "mistral-large-latest",
            &format!("{}/v1", server.origin()),
            server.deps(),
        )
        .unwrap();
        provider
            .chat(&JsString::from("sys"), foreign(), vec![], None)
            .await
            .unwrap();
        let body = server.bodies().remove(0);
        let built = items(body.get("messages").unwrap());
        let call_ids: Vec<String> = built
            .iter()
            .flat_map(|m| m.get("tool_calls").map_or(&[][..], items))
            .map(|c| str_of(c.get("id").unwrap()))
            .collect();
        let result_ids: Vec<String> = built
            .iter()
            .filter(|m| str_of(m.get("role").unwrap()) == "tool")
            .map(|m| str_of(m.get("tool_call_id").unwrap()))
            .collect();
        assert_eq!(call_ids.len(), 2);
        for id in &call_ids {
            assert!(
                id.chars().count() == 9 && id.chars().all(|c| c.is_ascii_alphanumeric()),
                "{id}"
            );
        }
        assert_eq!(call_ids.iter().collect::<HashSet<_>>().len(), 2);
        assert_eq!(result_ids, call_ids);
    });
}

#[test]
fn ollama_ids_are_unique_across_turns() {
    run(|| async {
        let server = Server::new(vec![json_reply(
            200,
            r#"{"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"file_read","arguments":{"path":"a"}}}]},"done":true}"#,
        )]);
        let provider = OllamaProvider::new("llama3.3", &server.origin(), server.http());
        let mut ids = Vec::new();
        for _ in 0..2 {
            let response = provider
                .chat(&JsString::from("sys"), vec![user("hi")], vec![], None)
                .await
                .unwrap();
            ids.push(response.tool_calls[0].id.clone());
        }
        assert_ne!(ids[0], ids[1]);
    });
}

// ─── reasoning-stream.test.ts ────────────────────────────────────────────────

fn completion_chunk(delta: &str, finish: &str) -> String {
    format!("data: {{\"choices\":[{{\"delta\":{delta},\"finish_reason\":{finish}}}]}}\n\n")
}

/// Streams `frames` and then the end; the text and the non-final chunks seen.
async fn streamed(frames: Vec<String>) -> (String, Vec<String>) {
    let mut pieces = frames;
    pieces.push(completion_chunk("{}", "\"stop\""));
    pieces.push("data: [DONE]\n\n".to_owned());
    let pieces: Vec<&str> = pieces.iter().map(String::as_str).collect();
    let server = Server::new(vec![sse(&pieces)]);
    let provider = OpenAiProvider::new(
        openai_key().as_str(),
        "gpt-5.2",
        &format!("{}/v1", server.origin()),
        "OpenAI",
        server.deps(),
    )
    .unwrap();
    let (result, chunks) = stream(&provider, "hi").await;
    (result.unwrap().text.to_string_lossy(), chunks)
}

async fn reads_reasoning(delta: &str, reasoning: &str) {
    let (text, chunks) = streamed(vec![completion_chunk(delta, "null")]).await;
    assert_eq!(text, format!("<reasoning>\n{reasoning}\n</reasoning>\n\n"));
    // A heartbeat, not text.
    assert_eq!(chunks, [""]);
}

/// The delta carries no reasoning: no reasoning block and no heartbeat.
async fn reads_none(frame: String, content: &str) {
    let tail = completion_chunk(r#"{"content":"x"}"#, "null");
    let (text, chunks) = streamed(vec![frame, tail]).await;
    assert_eq!(text, format!("{content}x"));
    let expected: Vec<&str> = [content, "x"]
        .into_iter()
        .filter(|c| !c.is_empty())
        .collect();
    assert_eq!(chunks, expected);
}

#[test]
fn reads_reasoning_content() {
    run(|| async {
        reads_reasoning(
            r#"{"reasoning_content":"We need answer JSON"}"#,
            "We need answer JSON",
        )
        .await;
    });
}

#[test]
fn reads_the_shorter_spelling() {
    run(|| async {
        reads_reasoning(r#"{"reasoning":"thinking"}"#, "thinking").await;
    });
}

#[test]
fn an_empty_string_is_no_reasoning() {
    run(|| async {
        for delta in [
            r#"{"content":"","reasoning_content":""}"#,
            r#"{"content":"","reasoning_content":null}"#,
        ] {
            reads_none(completion_chunk(delta, "null"), "").await;
        }
    });
}

#[test]
fn a_content_only_delta_has_no_reasoning() {
    run(|| async {
        reads_none(
            completion_chunk(r#"{"content":"{\"nodes\":[]}"}"#, "null"),
            r#"{"nodes":[]}"#,
        )
        .await;
    });
}

#[test]
fn a_chunk_with_no_delta_is_survived() {
    run(|| async {
        reads_none("data: {\"choices\":[{}]}\n\n".to_owned(), "").await;
    });
}

// ─── stream-liveness.test.ts ─────────────────────────────────────────────────

const BUDGET_MS: f64 = 1_000.0;

type Read = Task<Result<Option<Vec<u8>>, Thrown>>;

/// An SSE body the test writes to; aborting the request ends it, as a socket does.
#[derive(Default)]
struct Pipe {
    queue: RefCell<VecDeque<Vec<u8>>>,
    pending: RefCell<Option<Read>>,
    closed: Cell<bool>,
    aborted: Cell<bool>,
}

impl Pipe {
    fn wake(&self, value: Result<Option<Vec<u8>>, Thrown>) -> bool {
        let pending = self.pending.borrow_mut().take();
        match pending {
            Some(task) => {
                task.settle(value);
                true
            }
            None => false,
        }
    }

    fn send(&self, frame: &str) {
        if self.aborted.get() {
            return;
        }
        let bytes = frame.as_bytes().to_vec();
        if self.pending.borrow().is_some() {
            self.wake(Ok(Some(bytes)));
        } else {
            self.queue.borrow_mut().push_back(bytes);
        }
    }

    fn end(&self) {
        self.closed.set(true);
        self.wake(Ok(None));
    }

    fn abort(&self) {
        self.aborted.set(true);
        self.wake(Err(Thrown::abort_error()));
    }
}

impl BodyStream for Pipe {
    fn read(&self) -> Read {
        let task = Task::pending();
        let queued = self.queue.borrow_mut().pop_front();
        if self.aborted.get() {
            task.settle(Err(Thrown::abort_error()));
        } else if let Some(chunk) = queued {
            task.settle(Ok(Some(chunk)));
        } else if self.closed.get() {
            task.settle(Ok(None));
        } else {
            *self.pending.borrow_mut() = Some(task.clone());
        }
        task
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        let task = Task::pending();
        task.settle(Ok(()));
        task
    }
}

/// `mockFetch` answering with the pipe.
struct Live(Rc<Pipe>);

impl Fetch for Live {
    fn fetch(&self, _: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        if let Some(signal) = init.signal {
            let pipe = self.0.clone();
            signal.add_listener(move |_| {
                pipe.abort();
                Ok(())
            });
        }
        let mut headers = Headers::new();
        headers.push("content-type", "text/event-stream");
        let task = Task::pending();
        task.settle(Ok(Response::new(200.0, headers, Some(self.0.clone()))));
        task
    }
}

struct Asked {
    answer: Task<Result<ProviderResponse, AppError>>,
    chunks: Rc<RefCell<String>>,
    backup_calls: Rc<Cell<u32>>,
    unresponsive: Rc<Cell<u32>>,
}

/// The member after the adapter under test, so an abort is visible as a failover.
struct Backup {
    capabilities: ProviderCapabilities,
    calls: Rc<Cell<u32>>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Backup {
    fn name(&self) -> String {
        "backup".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities.clone()
    }

    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.calls.set(self.calls.get() + 1);
        Ok(ProviderResponse {
            text: "backup".into(),
            tool_calls: vec![],
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input_tokens: 1.0,
                output_tokens: 1.0,
                total_tokens: 2.0,
                ..TokenUsage::default()
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

/// `chainOf(primary)` and `ask(chain)`: a real chain over `primary` and the backup.
fn ask(primary: Rc<dyn IAIProvider>) -> Asked {
    let chunks = Rc::new(RefCell::new(String::new()));
    let backup_calls = Rc::new(Cell::new(0));
    let unresponsive = Rc::new(Cell::new(0));
    let backup = Rc::new(Backup {
        capabilities: primary.capabilities(),
        calls: backup_calls.clone(),
    });
    let meta = |provider: String, model: &str| ChainAttemptMeta {
        provider,
        model: model.to_owned(),
        newcomer: None,
    };
    let seen = unresponsive.clone();
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    let chain = FallbackChainProvider::new(
        vec![primary.clone(), backup],
        FallbackChainOptions {
            attempt_timeout_ms: Some(BUDGET_MS),
            attempt_meta: vec![meta(primary.name(), "m"), meta("backup".to_owned(), "m")],
            on_model_unresponsive: Some(Rc::new(move |_: &str, _: &str| {
                seen.set(seen.get() + 1);
                Ok(())
            })),
            ..FallbackChainOptions::default()
        },
        &health,
    )
    .unwrap();
    let on_chunk: StreamCallback = {
        let chunks = chunks.clone();
        Rc::new(move |c: JsString| chunks.borrow_mut().push_str(&c.to_string_lossy()))
    };
    let answer = start(async move {
        chain
            .chat_stream(
                &JsString::from("sys"),
                vec![user("hi")],
                vec![],
                on_chunk,
                None,
            )
            .await
    });
    Asked {
        answer,
        chunks,
        backup_calls,
        unresponsive,
    }
}

/// Lets the pending reads run, then moves the clock.
async fn pass(ms: f64) {
    sleep(ms).await;
}

fn claude_event(data: &str) -> String {
    let event = json::parse(data).unwrap();
    format!(
        "event: {}\ndata: {data}\n\n",
        str_of(event.get("type").unwrap())
    )
}

fn claude_start() -> String {
    claude_event(
        r#"{"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude-sonnet-5","content":[],"stop_reason":null,"usage":{"input_tokens":1,"output_tokens":1}}}"#,
    )
}

fn claude_stop(reason: &str) -> String {
    claude_event(r#"{"type":"content_block_stop","index":0}"#)
        + &claude_event(&format!(
            r#"{{"type":"message_delta","delta":{{"stop_reason":"{reason}"}},"usage":{{"output_tokens":9}}}}"#
        ))
        + &claude_event(r#"{"type":"message_stop"}"#)
}

fn delta(d: &str) -> String {
    claude_event(&format!(
        r#"{{"type":"content_block_delta","index":0,"delta":{d}}}"#
    ))
}

fn block_start(block: &str) -> String {
    claude_event(&format!(
        r#"{{"type":"content_block_start","index":0,"content_block":{block}}}"#
    ))
}

fn live_claude(pipe: &Rc<Pipe>) -> Rc<dyn IAIProvider> {
    Rc::new(claude(Rc::new(Live(pipe.clone())), None))
}

#[track_caller]
fn assert_file_write(response: &ProviderResponse, id: &str) {
    assert_eq!(response.tool_calls.len(), 1);
    let call = &response.tool_calls[0];
    assert_eq!((&call.id, call.name.as_str()), (&id.into(), "file_write"));
    assert_eq!(
        json::stringify(&call.input.clone()).unwrap(),
        r#"{"path":"a.txt"}"#
    );
}

#[test]
fn claude_slow_tool_arguments_are_not_aborted() {
    run(|| async {
        use_virtual_time();
        let pipe = Rc::new(Pipe::default());
        let asked = ask(live_claude(&pipe));
        pass(0.0).await;

        pipe.send(
            &(claude_start()
                + &block_start(
                    r#"{"type":"tool_use","id":"toolu_1","name":"file_write","input":{}}"#,
                )
                + &delta(r#"{"type":"input_json_delta","partial_json":"{\"path\":"}"#)),
        );
        pass(BUDGET_MS * 5.0).await;
        pipe.send(
            &(delta(r#"{"type":"input_json_delta","partial_json":"\"a.txt\"}"}"#)
                + &claude_stop("tool_use")),
        );
        pipe.end();
        pass(0.0).await;

        let response = asked.answer.clone().await.unwrap();
        assert_file_write(&response, "toolu_1");
        assert!(response.tool_calls[0].provider_metadata.is_none());
        assert_eq!(asked.backup_calls.get(), 0);
        assert_eq!(asked.unresponsive.get(), 0);
        assert_eq!(asked.chunks.borrow().as_str(), "");
    });
}

#[test]
fn claude_withheld_thinking_is_not_aborted() {
    run(|| async {
        use_virtual_time();
        let pipe = Rc::new(Pipe::default());
        let asked = ask(live_claude(&pipe));
        pass(0.0).await;

        pipe.send(
            &(claude_start() + &block_start(r#"{"type":"thinking","thinking":"","signature":""}"#)),
        );
        pass(BUDGET_MS * 5.0).await;
        pipe.send(
            &(delta(r#"{"type":"signature_delta","signature":"sig"}"#)
                + &claude_event(r#"{"type":"content_block_stop","index":0}"#)
                + &claude_event(
                    r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#,
                )
                + &claude_event(
                    r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"done"}}"#,
                )
                + &claude_stop("end_turn")),
        );
        pipe.end();
        pass(0.0).await;

        let response = asked.answer.clone().await.unwrap();
        assert_eq!(response.text.to_string_lossy(), "done");
        assert_eq!(asked.backup_calls.get(), 0);
    });
}

#[test]
fn claude_silent_stream_is_aborted() {
    run(|| async {
        use_virtual_time();
        let pipe = Rc::new(Pipe::default());
        let asked = ask(live_claude(&pipe));

        pass(BUDGET_MS * 2.0).await;

        let response = asked.answer.clone().await.unwrap();
        assert_eq!(response.text.to_string_lossy(), "backup");
        assert_eq!(asked.backup_calls.get(), 1);
        assert_eq!(asked.unresponsive.get(), 1);
        assert!(pipe.aborted.get());
    });
}

#[test]
fn claude_pinging_stream_is_aborted() {
    run(|| async {
        use_virtual_time();
        let pipe = Rc::new(Pipe::default());
        let asked = ask(live_claude(&pipe));
        pass(0.0).await;

        pipe.send(&claude_start());
        for _ in 0..4 {
            pass(BUDGET_MS / 2.0).await;
            pipe.send(&claude_event(r#"{"type":"ping"}"#));
        }
        pass(0.0).await;

        assert_eq!(asked.backup_calls.get(), 1);
        assert_eq!(asked.unresponsive.get(), 1);
        let response = asked.answer.clone().await.unwrap();
        assert_eq!(response.text.to_string_lossy(), "backup");
    });
}

fn live_deps(pipe: &Rc<Pipe>) -> ProviderDeps {
    let server = Server::new(vec![]);
    ProviderDeps {
        http: Rc::new(Live(pipe.clone())),
        ..server.deps()
    }
}

type Make = fn(ProviderDeps) -> OpenAiProvider;

/// `describe.each`: chat-completions and Gemini.
fn completion_adapters() -> [(&'static str, Make); 2] {
    [
        ("chat-completions", |deps| {
            OpenAiProvider::new(
                openai_key().as_str(),
                "gpt-5.2",
                "https://api.openai.com/v1",
                "OpenAI",
                deps,
            )
            .unwrap()
        }),
        ("Gemini", |deps| {
            gemini::new(
                "k",
                "gemini-3-flash-preview",
                "https://generativelanguage.googleapis.com/v1beta/openai",
                deps,
            )
            .unwrap()
        }),
    ]
}

fn tool_delta(args: &str, id: Option<&str>) -> String {
    let mut function = String::new();
    let mut head = String::new();
    if let Some(id) = id {
        head = format!(r#""id":"{id}","type":"function","#);
        function = r#""name":"file_write","#.to_owned();
    }
    let args = json::stringify(&Value::from(args)).unwrap();
    completion_chunk(
        &format!(
            r#"{{"tool_calls":[{{"index":0,{head}"function":{{{function}"arguments":{args}}}}}]}}"#
        ),
        "null",
    )
}

#[test]
fn completions_slow_tool_arguments_are_not_aborted() {
    run(|| async {
        use_virtual_time();
        for (label, make) in completion_adapters() {
            let pipe = Rc::new(Pipe::default());
            let asked = ask(Rc::new(make(live_deps(&pipe))));
            pass(0.0).await;

            pipe.send(&tool_delta(r#"{"path":"#, Some("call_1")));
            pass(BUDGET_MS * 5.0).await;
            pipe.send(
                &(tool_delta(r#""a.txt"}"#, None)
                    + &completion_chunk("{}", "\"tool_calls\"")
                    + "data: [DONE]\n\n"),
            );
            pipe.end();
            pass(0.0).await;

            let response = asked.answer.clone().await.unwrap();
            assert_file_write(&response, "call_1");
            assert_eq!(asked.backup_calls.get(), 0, "{label}");
            assert_eq!(asked.unresponsive.get(), 0, "{label}");
            assert_eq!(asked.chunks.borrow().as_str(), "", "{label}");
        }
    });
}

#[test]
fn completions_empty_tool_call_list_is_not_life() {
    run(|| async {
        use_virtual_time();
        for (label, make) in completion_adapters() {
            let pipe = Rc::new(Pipe::default());
            let asked = ask(Rc::new(make(live_deps(&pipe))));
            pass(0.0).await;

            pipe.send(&completion_chunk(
                r#"{"role":"assistant","content":"","tool_calls":[]}"#,
                "null",
            ));
            pass(BUDGET_MS * 2.0).await;

            assert_eq!(asked.backup_calls.get(), 1, "{label}");
            let response = asked.answer.clone().await.unwrap();
            assert_eq!(response.text.to_string_lossy(), "backup", "{label}");
        }
    });
}

// ─── model-catalog-contract.test.ts ──────────────────────────────────────────

/// `SEED_IDS`.
fn seed_ids() -> Vec<String> {
    hardcoded_models().keys().cloned().collect()
}

/// `/-\d{8}$/`
fn date_suffixed(id: &str) -> bool {
    id.rsplit_once('-')
        .is_some_and(|(_, d)| d.chars().count() == 8 && d.bytes().all(|b| b.is_ascii_digit()))
}

#[test]
fn seed_has_no_date_suffixed_alias() {
    let offenders: Vec<String> = seed_ids()
        .into_iter()
        .filter(|id| id.starts_with("claude-") && date_suffixed(id))
        .collect();
    assert!(offenders.is_empty(), "{offenders:?}");
}

#[test]
fn seed_has_an_anthropic_model() {
    assert!(seed_ids().iter().any(|id| id.starts_with("claude-")));
}

#[test]
fn seed_claude_rows_have_sane_window_and_price() {
    for (id, row) in hardcoded_models().iter() {
        assert!(row.context_window > 0.0, "{id} contextWindow");
        assert!(row.max_output_tokens > 0.0, "{id} maxOutputTokens");
        assert!(
            row.input_price_per_million.unwrap() >= 0.0,
            "{id} inputPrice"
        );
        assert!(
            row.output_price_per_million.unwrap() >= 0.0,
            "{id} outputPrice"
        );
        assert!(
            row.max_output_tokens <= row.context_window,
            "{id} output <= context"
        );
    }
}

#[test]
fn preset_claude_provider_models_exist() {
    for preset in SYSTEM_PRESETS {
        let model = preset.provider_models.iter().find(|(p, _)| *p == "claude");
        if let Some((_, model)) = model {
            assert!(
                seed_ids().contains(&model.to_string()),
                "{}: {model}",
                preset.name
            );
        }
    }
}

fn tiers(preset: &SystemPreset) -> impl Iterator<Item = &'static str> {
    [
        preset.delegation_tier_local,
        preset.delegation_tier_cheap,
        preset.delegation_tier_standard,
        preset.delegation_tier_premium,
    ]
    .into_iter()
    .filter(|s| !s.trim().is_empty())
}

#[test]
fn every_delegation_tier_spec_parses() {
    for preset in SYSTEM_PRESETS {
        for spec in tiers(preset) {
            assert!(parse_tier_spec(spec).is_some(), "{}: {spec}", preset.name);
        }
    }
}

#[test]
fn preset_claude_tiers_point_at_real_models() {
    for preset in SYSTEM_PRESETS {
        for spec in tiers(preset) {
            let parsed = parse_tier_spec(spec).unwrap();
            if parsed.provider == "claude" {
                assert!(seed_ids().contains(&parsed.model.to_string()), "{spec}");
            }
        }
    }
}

#[test]
fn claude_default_model_is_in_the_catalog() {
    run(|| async {
        let server = Server::new(vec![json_reply(
            200,
            r#"{"content":[],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#,
        )]);
        claude(server.http(), Some(server.origin()))
            .chat(&JsString::from("sys"), vec![user("hi")], vec![], None)
            .await
            .unwrap();
        let model = str_of(server.bodies()[0].get("model").unwrap());
        assert!(seed_ids().contains(&model.to_string()), "{model}");
        assert!(!date_suffixed(&model), "{model} has a date suffix");
    });
}

#[test]
fn claude_offline_fallback_ids_are_real() {
    run(|| async {
        let server = Server::new(vec![json_reply(404, "{}")]);
        let provider = claude(server.http(), Some(server.origin()));
        let fallbacks = provider.list_models().unwrap().await.unwrap();
        assert!(!fallbacks.is_empty());
        for id in fallbacks {
            assert!(seed_ids().contains(&id.to_string()), "fallback {id}");
            assert!(!date_suffixed(&id), "{id} has a date suffix");
        }
    });
}

fn claude_options() -> Vec<&'static str> {
    PROVIDER_MODEL_OPTIONS
        .iter()
        .filter(|(provider, _)| *provider == "claude")
        .flat_map(|(_, options)| options.iter().map(|o| o.model))
        .collect()
}

#[test]
fn offered_claude_options_exist() {
    let offered = claude_options();
    assert!(!offered.is_empty());
    for model in offered {
        assert!(
            seed_ids().contains(&model.to_string()),
            "offered model {model}"
        );
    }
}

#[test]
fn offered_claude_options_have_no_date_suffix() {
    for model in claude_options() {
        assert!(!date_suffixed(model), "{model} has a date suffix");
    }
}

// ─── mock-kimi-hook-stream.test.ts ───────────────────────────────────────────

// What `scripts/release/mock-kimi-hook.mjs` streams for the two prompts, recorded from it.
fn hook_chunk(choices: &str, extra: &str) -> String {
    format!(
        r#"data: {{"id":"chatcmpl-smoke","object":"chat.completion.chunk","created":1798200634,"model":"kimi-for-coding","choices":{choices}{extra}}}"#
    ) + "\n\n"
}

fn hook_delta(delta: &str) -> String {
    hook_chunk(
        &format!(r#"[{{"index":0,"delta":{delta},"finish_reason":null}}]"#),
        "",
    )
}

fn hook_stream(mut deltas: Vec<String>, finish: &str) -> Reply {
    deltas.insert(0, hook_delta(r#"{"role":"assistant","content":""}"#));
    deltas.push(hook_chunk(
        &format!(r#"[{{"index":0,"delta":{{}},"finish_reason":"{finish}"}}]"#),
        "",
    ));
    deltas.push(hook_chunk(
        "[]",
        r#","usage":{"prompt_tokens":100,"completion_tokens":50,"total_tokens":150}"#,
    ));
    deltas.push("data: [DONE]\n\n".to_owned());
    sse(&[&deltas.concat()])
}

/// The hook answers a stream by these three: the path, `stream: true` and the last user text.
#[track_caller]
fn assert_asked(server: &Server, prompt: &str) {
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].target, "/coding/v1/chat/completions");
    let body = json::parse(&String::from_utf8_lossy(&requests[0].body)).unwrap();
    assert_eq!(body.get("stream"), Some(&Value::Bool(true)));
    let last = items(body.get("messages").unwrap()).last().unwrap();
    assert_eq!(str_of(last.get("role").unwrap()), "user");
    assert_eq!(str_of(last.get("content").unwrap()), prompt);
}

fn smoke_kimi(server: &Server) -> OpenAiProvider {
    kimi::new(
        "smoke-kimi-key",
        "kimi-for-coding",
        &format!("{}/coding/v1", server.origin()),
        server.deps(),
    )
    .unwrap()
}

#[test]
fn hook_text_reply_parses() {
    run(|| async {
        let server = Server::new(vec![hook_stream(
            vec![
                hook_delta(r#"{"content":"Nice to meet yo"}"#),
                hook_delta(r#"{"content":"u, CodexTester."}"#),
            ],
            "stop",
        )]);
        let (response, chunks) = stream(&smoke_kimi(&server), "My name is CodexTester").await;
        assert_asked(&server, "My name is CodexTester");
        let response = response.unwrap();
        assert_eq!(
            response.text.to_string_lossy(),
            "Nice to meet you, CodexTester."
        );
        assert_eq!(chunks.concat(), "Nice to meet you, CodexTester.");
        assert_eq!(response.stop_reason.as_str(), "end_turn");
        assert_eq!(response.usage.unwrap().input_tokens, 100.0);
    });
}

#[test]
fn hook_tool_call_parses() {
    run(|| async {
        let server = Server::new(vec![hook_stream(
            vec![
                hook_delta(r#"{"content":"Creating the s"}"#),
                hook_delta(r#"{"content":"moke file now."}"#),
                hook_delta(
                    r#"{"tool_calls":[{"index":0,"id":"tool-autonomy","type":"function","function":{"name":"file_write","arguments":"{\"path\":\"Assets/autonomy-proof.txt\",\"content\":\"autonomy ok\\n\"}"}}]}"#,
                ),
            ],
            "tool_calls",
        )]);
        let prompt =
            "Use file_write to create Assets/autonomy-proof.txt with exact content 'autonomy ok'.";
        let (response, _) = stream(&smoke_kimi(&server), prompt).await;
        assert_asked(&server, prompt);
        let response = response.unwrap();
        assert_eq!(response.stop_reason.as_str(), "tool_use");
        assert_eq!(response.tool_calls.len(), 1);
        let call = &response.tool_calls[0];
        assert!(call.provider_metadata.is_none());
        assert_eq!(
            (&call.id, call.name.as_str()),
            (&"tool-autonomy".into(), "file_write")
        );
        assert_eq!(
            json::stringify(&call.input.clone()).unwrap(),
            r#"{"path":"Assets/autonomy-proof.txt","content":"autonomy ok\n"}"#
        );
    });
}
