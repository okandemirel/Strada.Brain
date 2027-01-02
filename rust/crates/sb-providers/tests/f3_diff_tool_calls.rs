//! F3-DIFF item 1: tool calls with no `id`, or one that is no string, and arguments that are no
//! object, as recorded from the original by `rust/fixtures/sb-providers/F3-DIFF/record.ts`: what
//! each client reads from such a reply and the bytes it sends back.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_log::runtime_paths::Env;
use sb_net::net::Client;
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
use sb_rt::{Task, run};

/// The hosts the clients name for themselves go to the server too.
struct Local(String);

impl sb_net::net::Fetch for Local {
    fn fetch(
        &self,
        url: &str,
        init: sb_net::net::RequestInit,
    ) -> Task<Result<sb_net::net::Response, sb_net::net::Thrown>> {
        let url = url
            .strip_prefix("https://chatgpt.com")
            .map_or_else(|| url.to_owned(), |rest| format!("{}{rest}", self.0));
        Client::global().fetch(&url, init)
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

fn text(value: &Value, key: &str) -> String {
    value.get(key).unwrap().as_str().unwrap().to_string_lossy()
}

fn field(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or(Value::Undefined)
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).unwrap_or_default()
}

fn words(value: &Value) -> JsString {
    value.as_str().unwrap().clone()
}

fn message(value: &Value) -> ConversationMessage {
    if text(value, "role") == "assistant" {
        let calls = list(value, "tool_calls")
            .iter()
            .map(|call| ToolCall {
                id: field(call, "id"),
                name: ToolName::of(call.get("name")),
                input: field(call, "input"),
                provider_metadata: call
                    .get("providerMetadata")
                    .and_then(Value::as_object)
                    .cloned(),
            })
            .collect();
        return ConversationMessage::Assistant(AssistantMessage {
            content: words(&field(value, "content")),
            tool_calls: Some(calls),
            stop_reason: None,
        });
    }
    let content = match value.get("content").unwrap() {
        Value::String(s) => UserContent::Text(s.clone()),
        _ => UserContent::Blocks(
            list(value, "content")
                .iter()
                .map(|block| MessageContent::ToolResult {
                    tool_use_id: field(block, "tool_use_id"),
                    content: words(&field(block, "content")),
                    is_error: None,
                })
                .collect(),
        ),
    };
    ConversationMessage::User(UserMessage { content })
}

fn provider(kind: &str, model: &str, origin: &str, work: &str) -> Rc<dyn IAIProvider> {
    let http: Http = Rc::new(Local(origin.to_owned()));
    let env: Env = [
        ("HOME", work),
        ("CODEX_HOME", work),
        ("ANTHROPIC_BASE_URL", origin),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    let deps = ProviderDeps {
        http: http.clone(),
        env: env.clone(),
        spawn_sync: Rc::new(Codex),
    };
    let path = match kind {
        "gemini" => "/base/v1beta/openai",
        "kimi" => "/base/coding/v1",
        "ollama" | "claude" => "/base",
        _ => "/base/v1",
    };
    let base = format!("{origin}{path}");
    let openai = |built: Result<OpenAiProvider, AppError>| -> Rc<dyn IAIProvider> {
        Rc::new(built.unwrap())
    };
    match kind {
        "claude" => Rc::new(ClaudeProvider::new(
            ClaudeAuth::ApiKey("key-1".to_owned()),
            Some(model),
            http,
            &env,
        )),
        "ollama" => Rc::new(OllamaProvider::new(model, &base, http)),
        "openai" => openai(OpenAiProvider::new(
            OpenAiProviderAuth::from("key-1"),
            model,
            &base,
            "OpenAI",
            deps,
        )),
        "openai-subscription" => openai(OpenAiProvider::new(
            OpenAiProviderAuth::ChatGptSubscription(ChatGptSubscriptionAuth {
                access_token: Some("tok-chatgpt".to_owned()),
                account_id: Some("acct-1".to_owned()),
                auth_file: Some(format!("{work}/auth.json")),
                account_listed_model: None,
            }),
            model,
            &base,
            "OpenAI",
            deps,
        )),
        "gemini" => openai(gemini::new("key-1", model, &base, deps)),
        "deepseek" => openai(deepseek::new("key-1", model, &base, deps)),
        "kimi" => openai(kimi::new("key-1", model, &base, deps)),
        "minimax" => openai(minimax::new("key-1", model, &base, deps)),
        "groq" => openai(groq::new("key-1", model, &base, deps)),
        "mistral" => openai(mistral::new("key-1", model, &base, deps)),
        "together" => openai(together::new("key-1", model, &base, deps)),
        "fireworks" => openai(fireworks::new("key-1", model, &base, deps)),
        "openrouter" => openai(openrouter::new("key-1", model, &base, deps)),
        "opencode" => openai(opencode::new(
            "key-1",
            model,
            &base,
            "OpenCode (Zen/Go)",
            deps,
        )),
        "qwen" => openai(qwen::new("key-1", model, &base, deps)),
        other => panic!("kind {other}"),
    }
}

fn served(status: u16, content_type: &str, body: Vec<u8>) -> Reply {
    Reply {
        status,
        headers: vec![
            ("content-type".to_owned(), content_type.to_owned()),
            ("connection".to_owned(), "close".to_owned()),
        ],
        body: Body::Whole(body),
    }
}

/// One `chat` or `chatStream`: the request's bytes and what came of the call.
async fn ask(
    sink: &Sink,
    provider: Rc<dyn IAIProvider>,
    messages: Vec<ConversationMessage>,
    stream: bool,
    reply: Reply,
) -> (Option<String>, Result<ProviderResponse, AppError>) {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
    let taken = seen.clone();
    let mut reply = Some(reply);
    sink.reset(Box::new(move |request| {
        taken
            .lock()
            .unwrap()
            .get_or_insert_with(|| String::from_utf8(request.body.clone()).unwrap());
        reply.take()
    }));
    let system: JsString = "sys".into();
    let result = if stream {
        let chunks = Rc::new(RefCell::new(Vec::new()));
        let into = chunks.clone();
        provider
            .as_streaming()
            .unwrap()
            .chat_stream(
                &system,
                messages,
                Vec::new(),
                Rc::new(move |c: JsString| into.borrow_mut().push(c)),
                None,
            )
            .await
    } else {
        provider.chat(&system, messages, Vec::new(), None).await
    };
    let body = seen.lock().unwrap().take();
    (body, result)
}

fn refused() -> Reply {
    served(
        400,
        "application/json",
        b"{\"error\":{\"message\":\"no\"}}".to_vec(),
    )
}

/// The ids Ollama's client makes up are random.
fn masked(text: &str) -> String {
    let mut out = text.to_owned();
    let found: Vec<usize> = out.match_indices("ollama-").map(|(at, _)| at + 7).collect();
    for at in found {
        if out
            .get(at..at + 36)
            .is_some_and(|id| id.matches('-').count() == 4)
        {
            out.replace_range(at..at + 36, "00000000-0000-4000-8000-000000000000");
        }
    }
    out
}

/// Mistral sends a hash of the id in its place, which differs with a random id.
fn hashed(body: &str) -> String {
    let mark = "\"tool_calls\":[{\"id\":\"";
    let id = body
        .split_once(mark)
        .and_then(|(_, after)| after.split_once('"'));
    match id {
        Some((id, _)) if id.bytes().all(|b| b.is_ascii_alphanumeric()) => body.replace(id, "{ID}"),
        _ => body.to_owned(),
    }
}

fn calls_of(calls: &[ToolCall]) -> String {
    let calls = calls
        .iter()
        .map(|c| {
            let mut out = sb_js::json::Object::new();
            out.insert("id", c.id.clone());
            out.insert("name", c.name.value());
            out.insert("input", c.input.clone());
            if let Some(metadata) = &c.provider_metadata {
                out.insert("providerMetadata", metadata.clone());
            }
            Value::Object(out)
        })
        .collect::<Vec<_>>();
    masked(&json::stringify(&Value::Array(calls)).unwrap())
}

fn differs(what: &str, want: Option<&str>, got: Option<&str>) -> Option<String> {
    (want != got).then(|| format!("{what}\n  want {want:?}\n  got  {got:?}"))
}

fn wanted(case: &Value, key: &str) -> Option<String> {
    case.get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

fn failure(error: &AppError) -> String {
    format!("{}: {}", error.name, error.message)
}

async fn replay(case: &Value, sink: &Sink, work: &str) -> Vec<String> {
    let origin = sink.origin();
    let name = text(case, "name");
    let kind = text(case, "kind");
    let client = |kind: &str, model: &str| provider(kind, model, &origin, work);
    let mut wrong = Vec::new();
    // What a call that only sends came to, against the recorded `body` or `err`.
    let sent = |what: String, want: &Value, body: Option<String>, got: Result<_, AppError>| {
        let got: Result<ProviderResponse, AppError> = got;
        match want.get("err") {
            Some(err) => differs(
                &what,
                Some(&format!("{}: {}", text(err, "name"), text(err, "message"))),
                got.err().as_ref().map(failure).as_deref(),
            ),
            None => {
                // Only Ollama's client makes ids up.
                let random = kind == "ollama" && what.ends_with("back to mistral");
                let shown = |body: String| if random { hashed(&body) } else { body };
                differs(
                    &what,
                    wanted(want, "body").map(&shown).as_deref(),
                    body.as_deref().map(masked).map(&shown).as_deref(),
                )
            }
        }
    };
    if text(case, "type") == "history" {
        let messages = list(case, "messages").iter().map(message).collect();
        let provider = client(&kind, &text(case, "model"));
        let (body, got) = ask(sink, provider, messages, false, refused()).await;
        wrong.extend(sent(name, case, body, got));
        return wrong;
    }
    let reply = case.get("reply").unwrap();
    let headers = reply.get("headers").unwrap();
    let reply = served(
        200,
        &text(headers, "content-type"),
        text(reply, "body").into_bytes(),
    );
    let stream = case.get("stream") == Some(&Value::Bool(true));
    let go = ConversationMessage::User(UserMessage {
        content: UserContent::Text("go".into()),
    });
    let provider = client(&kind, &text(case, "model"));
    let (_, got) = ask(sink, provider, vec![go.clone()], stream, reply).await;
    let response = match (case.get("ok"), got) {
        (Some(ok), Ok(response)) => {
            let want = json::stringify(ok.get("toolCalls").unwrap()).unwrap();
            wrong.extend(differs(
                &format!("{name}: calls"),
                Some(&want),
                Some(&calls_of(&response.tool_calls)),
            ));
            response
        }
        (_, got) => {
            let want = case
                .get("err")
                .map(|e| format!("{}: {}", text(e, "name"), text(e, "message")));
            wrong.extend(differs(
                &format!("{name}: outcome"),
                want.as_deref(),
                got.err().as_ref().map(failure).as_deref(),
            ));
            return wrong;
        }
    };
    let results = response
        .tool_calls
        .iter()
        .map(|call| MessageContent::ToolResult {
            tool_use_id: call.id.clone(),
            content: "done".into(),
            is_error: None,
        })
        .collect();
    let messages = vec![
        go,
        ConversationMessage::Assistant(AssistantMessage {
            content: response.text,
            tool_calls: Some(response.tool_calls),
            stop_reason: None,
        }),
        ConversationMessage::User(UserMessage {
            content: UserContent::Blocks(results),
        }),
    ];
    for back in list(case, "back") {
        let to = text(back, "kind");
        let provider = client(&to, &text(back, "model"));
        let (body, got) = ask(sink, provider, messages.clone(), false, refused()).await;
        wrong.extend(sent(format!("{name}: back to {to}"), back, body, got));
    }
    wrong
}

#[test]
fn odd_tool_calls_are_read_and_sent_back_as_the_original_does() {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-providers/F3-DIFF/cases.json");
    let fixture = json::parse(&sb_replay::read_to_string(file).unwrap()).unwrap();
    let cases = list(&fixture, "cases").to_vec();
    assert!(cases.len() > 600);
    let temp = sb_replay::TempDir::new().unwrap();
    let work = temp.path();
    sb_log::create_logger("error", &temp.join("replay.log")).unwrap();
    let failures = run(async move {
        let sink = Sink::start(Box::new(|_| None)).unwrap();
        let mut failures = Vec::new();
        for case in &cases {
            failures.extend(replay(case, &sink, &work).await);
        }
        failures
    })
    .unwrap();
    let shown = failures
        .iter()
        .take(std::env::var("SHOW").map_or(8, |n| n.parse().unwrap()))
        .cloned()
        .collect::<Vec<_>>()
        .join("\n\n");
    assert!(
        failures.is_empty(),
        "{} outcomes differ\n{shown}",
        failures.len()
    );
}
