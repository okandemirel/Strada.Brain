//! The microtask turns of one `chat` and one `chatStream` of each client over an answer that is
//! already there, against `fixtures/sb-net/W12-NET1/provider-ticks.ts`. The OpenAI clients and
//! Ollama take the originals' turns. Claude does not: the original reads its answers through
//! Anthropic's SDK, whose own turns the port has not, so its two calls made together over
//! answers that are already there settle the other way round.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, IStreamingProvider};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::claude::{ClaudeAuth, ClaudeProvider};
use sb_providers::agents::providers::ollama::OllamaProvider;
use sb_providers::agents::providers::openai::{
    ChatGptSubscriptionAuth, OpenAiProvider, OpenAiProviderAuth, ProviderDeps,
};
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};
use sb_rt::{Task, start};
use sb_security::security::browser_security::FetchBody;

/// A task that has its value already.
fn ready<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

/// A body that is there at once.
struct Ready(RefCell<Option<Vec<u8>>>);

impl BodyStream for Ready {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        ready(Ok(self.0.borrow_mut().take()))
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        ready(Ok(()))
    }
}

struct Answers(Value);

fn text(value: &Value, key: &str) -> String {
    let found = value.get(key).and_then(Value::as_str);
    found.map(JsString::to_string_lossy).unwrap_or_default()
}

impl Fetch for Answers {
    fn fetch(&self, _: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let sent = match &init.body {
            Some(FetchBody::Text(text)) => text.clone(),
            Some(FetchBody::Bytes(bytes)) => String::from_utf8_lossy(bytes).into_owned(),
            None => String::new(),
        };
        let streamed = sent.contains(r#""stream":true"#);
        let body = text(&self.0, if streamed { "stream" } else { "chat" });
        let kind = if body.starts_with('{') && !streamed {
            "application/json"
        } else {
            "text/event-stream"
        };
        let headers = Headers::from_init(&[("content-type".to_owned(), kind.to_owned())]).unwrap();
        let body: Rc<dyn BodyStream> = Rc::new(Ready(RefCell::new(Some(body.into()))));
        ready(Ok(Response::new(200.0, headers, Some(body))))
    }
}

type Client = (Rc<dyn IAIProvider>, Option<Rc<dyn IStreamingProvider>>);

fn client(name: &str, answers: Value) -> Client {
    let http: Rc<dyn Fetch> = Rc::new(Answers(answers));
    let env = sb_log::runtime_paths::Env::default();
    let deps = ProviderDeps {
        http: http.clone(),
        env: env.clone(),
        spawn_sync: Rc::new(NoCodex),
    };
    let base = "http://answers.invalid/v1";
    let openai = |auth, deps| {
        let made = Rc::new(OpenAiProvider::new(auth, "gpt-5.2", base, "OpenAI", deps).unwrap());
        (
            made.clone() as Rc<dyn IAIProvider>,
            Some(made as Rc<dyn IStreamingProvider>),
        )
    };
    match name {
        "claude" => {
            let auth = ClaudeAuth::ApiKey("invented".to_owned());
            let made = Rc::new(ClaudeProvider::new(
                auth,
                Some("claude-sonnet-5"),
                http,
                &env,
            ));
            (made.clone(), Some(made))
        }
        "openai" => openai(OpenAiProviderAuth::from("invented"), deps),
        "openai subscription" => openai(
            OpenAiProviderAuth::ChatGptSubscription(ChatGptSubscriptionAuth {
                access_token: Some("invented".to_owned()),
                account_id: Some("account".to_owned()),
                auth_file: None,
                account_listed_model: None,
            }),
            deps,
        ),
        "ollama" => {
            let made = OllamaProvider::new("llama3", "http://answers.invalid", http);
            (Rc::new(made), None)
        }
        other => panic!("no client {other}"),
    }
}

struct NoCodex;

impl SpawnSync for NoCodex {
    fn spawn_sync(
        &self,
        _: &str,
        _: &[&str],
        _: SyncOptions,
    ) -> Result<SyncResult, sb_contracts::AppError> {
        Ok(SyncResult::default())
    }
}

fn ask(client: &Client, method: &str) -> Task<()> {
    let (plain, streaming) = (client.0.clone(), client.1.clone());
    let messages = vec![ConversationMessage::User(UserMessage {
        content: UserContent::Text("hi".into()),
    })];
    let system = JsString::from("system");
    if method == "chat" {
        start(async move {
            plain.chat(&system, messages, vec![], None).await.unwrap();
        })
    } else {
        start(async move {
            streaming
                .unwrap()
                .chat_stream(&system, messages, vec![], Rc::new(|_| {}), None)
                .await
                .unwrap();
        })
    }
}

async fn turns(made: Task<()>) -> u32 {
    let mut count = 0;
    while !made.is_settled() && count < 5_000 {
        sb_rt::yield_now().await;
        count += 1;
    }
    count
}

/// The recorder learns of the end one turn late, through its `then`.
const LEARNS_LATE: f64 = 1.0;

async fn play(case: Value, seen: Rc<Cell<u32>>) {
    let name = &*text(&case, "name");
    let client = client(name, case.get("answers").unwrap().clone());
    let original = case.get("turns").unwrap();
    let methods: Vec<&str> = ["chatStream", "chat"]
        .into_iter()
        .filter(|m| original.get(m).is_some())
        .collect();
    for method in &methods {
        ask(&client, method).await;
    }
    for method in &methods {
        let count = turns(ask(&client, method)).await;
        let recorded = original.get(method).and_then(Value::as_number).unwrap();
        match name {
            "claude" => assert!(count < 5_000, "{name} {method} never settles"),
            _ => assert_eq!(f64::from(count) + LEARNS_LATE, recorded, "{name} {method}"),
        }
    }
    let order = Rc::new(RefCell::new(Vec::new()));
    let both: Vec<_> = methods
        .iter()
        .map(|method| {
            let (made, order, method) = (ask(&client, method), order.clone(), *method);
            start(async move {
                made.await;
                order.borrow_mut().push(method);
            })
        })
        .collect();
    for one in both {
        one.await;
    }
    let expected: Vec<String> = case
        .get("order")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|m| m.as_str().unwrap().to_string_lossy())
        .collect();
    match name {
        "claude" => assert_eq!(*order.borrow(), ["chatStream", "chat"], "{name}"),
        _ => assert_eq!(*order.borrow(), expected, "{name}"),
    }
    seen.set(seen.get() + 1);
}

#[test]
fn two_calls_made_together_settle_in_the_original_s_order() {
    let fixture = sb_replay::fixture_str!("sb-net/W12-NET1/provider-ticks.json");
    let cases = json::parse(fixture).unwrap().as_array().unwrap().to_vec();
    let temp = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("error", &temp.join("ticks.log")).unwrap();
    let seen = Rc::new(Cell::new(0));
    for case in cases {
        sb_rt::run(play(case, seen.clone())).unwrap();
    }
    assert_eq!(seen.get(), 4);
}
