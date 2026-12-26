//! `agents/conversation-normalizer.providers.test.ts`, the adapter cases (#69). The original
//! calls each adapter's private `buildMessages`; here the request the adapter sends is read off
//! a server on this machine.
#![allow(clippy::unwrap_used)]

mod support;

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ConversationMessage;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_net::net::{Client, Fetch, RequestInit, Response, Thrown};
use sb_providers::agents::providers::claude::{ClaudeAuth, ClaudeProvider};
use sb_providers::agents::providers::gemini;
use sb_providers::agents::providers::http::Http;
use sb_providers::agents::providers::openai::{OpenAiProvider, ProviderDeps};
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};
use sb_replay::sink::{Reply, Sink};
use sb_rt::Task;
use sb_session::agents::conversation_normalizer::normalize_conversation;
use sb_session::agents::message::{Message, assistant, object, to_contract, user};
use sb_session::agents::orchestrator_session_manager_task_turn::task_turn;
use support::{messages, parse};

fn session() -> Vec<Message> {
    let call_a = messages(&parse(
        r#"[{"role":"assistant","content":"","tool_calls":[{"id":"call_a","name":"file_read","input":{}}]}]"#,
    ));
    let result = Value::Object(object([
        ("type", "tool_result".into()),
        ("tool_use_id", "call_a".into()),
        ("content", "ok".into()),
    ]));
    let input = [
        task_turn("old request"),
        assistant("done"),
        call_a[0].clone(),
        task_turn("new request"),
        user(Value::Array(vec![
            result,
            Value::Object(object([
                ("type", "text".into()),
                ("text", "[VERIFY] gate".into()),
            ])),
        ])),
    ];
    normalize_conversation(&input)
        .unwrap()
        .unwrap_or_else(|| input.to_vec())
}

fn said(messages: &[Message]) -> String {
    messages
        .iter()
        .map(|m| json::stringify(&Value::Object((**m).clone())).unwrap())
        .collect()
}

struct Net;

/// No adapter here runs a program.
struct NoSpawn;

impl SpawnSync for NoSpawn {
    fn spawn_sync(
        &self,
        command: &str,
        _: &[&str],
        _: SyncOptions,
    ) -> Result<SyncResult, AppError> {
        Err(AppError::new(format!("no program is run: {command}")))
    }
}

impl Fetch for Net {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        Client::global().fetch(url, init)
    }
}

/// The `messages` of the one request `send` makes with the session, and the session after.
fn wire<F: Future<Output = ()> + 'static>(
    reply: &'static str,
    send: impl FnOnce(String, Http, Vec<ConversationMessage>) -> F + Send + 'static,
) -> Vec<Value> {
    let sink = Sink::start(Box::new(move |_| {
        let mut reply = Reply::json(200, reply);
        reply
            .headers
            .push(("connection".to_owned(), "close".to_owned()));
        Some(reply)
    }))
    .unwrap();
    let origin = sink.origin();
    static LOGS: std::sync::OnceLock<sb_replay::TempDir> = std::sync::OnceLock::new();
    let logs = LOGS.get_or_init(|| sb_replay::TempDir::new().unwrap());
    sb_log::create_logger("error", &logs.join("test.log")).unwrap();
    std::thread::spawn(move || {
        sb_rt::run(async move {
            let session = session();
            let before = said(&session);
            let copy = session.iter().map(|m| to_contract(m)).collect();
            send(origin, Rc::new(Net), copy).await;
            assert_eq!(said(&session), before);
        })
        .unwrap();
    })
    .join()
    .unwrap();
    let body = String::from_utf8(sink.take().remove(0).body).unwrap();
    match json::parse(&body).unwrap().get("messages") {
        Some(Value::Array(sent)) => sent[sent.len() - 3..].to_vec(),
        other => panic!("no messages: {other:?}"),
    }
}

fn text_of(value: &Value) -> String {
    json::stringify(value).unwrap()
}

#[test]
fn anthropic_the_result_turn_and_the_persons_turn_go_out_as_two_user_messages() {
    let sent = wire(
        r#"{"content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#,
        |origin, http, messages| async move {
            let env = [("ANTHROPIC_BASE_URL".to_owned(), origin)]
                .into_iter()
                .collect();
            let key = ["test-", "key"].concat();
            ClaudeProvider::new(ClaudeAuth::ApiKey(key), None, http, &env)
                .chat(&JsString::from("System"), messages, Vec::new(), None)
                .await
                .unwrap();
        },
    );
    let shown: Vec<String> = sent.iter().map(text_of).collect();
    assert_eq!(
        shown,
        [
            r#"{"role":"assistant","content":[{"type":"tool_use","id":"call_a","name":"file_read","input":{}}]}"#,
            r#"{"role":"user","content":[{"type":"tool_result","tool_use_id":"call_a","content":"ok"},{"type":"text","text":"[VERIFY] gate"}]}"#,
            r#"{"role":"user","content":"new request"}"#,
        ]
    );
}

fn openai_compatible(gemini_adapter: bool) {
    let sent = wire(
        r#"{"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}]}"#,
        move |origin, http, messages| async move {
            let deps = ProviderDeps {
                http,
                env: Default::default(),
                spawn_sync: Rc::new(NoSpawn),
            };
            let provider = if gemini_adapter {
                gemini::new("test-key", "gemini-3-flash-preview", &origin, deps).unwrap()
            } else {
                OpenAiProvider::new("test-key", "gpt-5.2", &origin, "OpenAI", deps).unwrap()
            };
            provider
                .chat(&JsString::from("System"), messages, Vec::new(), None)
                .await
                .unwrap();
        },
    );
    let shown: Vec<(String, String)> = sent
        .iter()
        .map(|m| {
            (
                text_of(m.get("role").unwrap()),
                text_of(m.get("content").unwrap()),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (r#""tool""#, r#""ok""#),
            (r#""user""#, r#""[VERIFY] gate""#),
            (r#""user""#, r#""new request""#),
        ]
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
    );
}

#[test]
fn openai_compatible_the_tool_message_the_gate_note_and_the_persons_text_are_three_messages() {
    openai_compatible(false);
}

#[test]
fn gemini_the_tool_message_the_gate_note_and_the_persons_text_are_three_messages() {
    openai_compatible(true);
}
