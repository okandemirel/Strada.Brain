//! The shared world of the W3-PRV4 `selection/` tests: the logger, a fresh roster, the seats, and
//! `tests/helpers/probe-endpoint.ts` as a stand-in `fetch`.
#![allow(dead_code, clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use sb_js::json::{self, Value};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_registry::ProbeProvider;
use sb_providers::agents::providers::selection::model_roster::ModelRosterStore;
use sb_providers::agents::providers::selection::probe_seats::{ConfiguredSeat, ProbeSeats};
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};
use sb_replay::TempDir;
use sb_rt::Task;

pub fn logger() {
    static DIR: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| TempDir::new().unwrap());
    sb_log::create_logger("error", &dir.join("test.log")).unwrap();
}

pub fn roster_at(path: &str) -> Rc<ModelRosterStore> {
    Rc::new(ModelRosterStore::new(sb_sqlite::Db::spawn().unwrap(), path).unwrap())
}

pub fn roster() -> Rc<ModelRosterStore> {
    roster_at(":memory:")
}

/// `{ list: () => seats }`; it builds no provider.
pub struct Seats(pub Vec<(String, String)>);

impl Seats {
    pub fn of(seats: &[(&str, &str)]) -> Rc<Self> {
        Rc::new(Self(
            seats
                .iter()
                .map(|(s, m)| ((*s).to_owned(), (*m).to_owned()))
                .collect(),
        ))
    }
}

impl ProbeSeats for Seats {
    fn list(&self) -> Vec<ConfiguredSeat> {
        self.0
            .iter()
            .map(|(seat, model)| ConfiguredSeat {
                seat: seat.clone(),
                configured_model: model.clone(),
            })
            .collect()
    }

    fn sends_schema(&self, _: &str) -> bool {
        true
    }

    fn create(&self, _: &str, _: &str) -> Option<ProbeProvider> {
        None
    }
}

// ── tests/helpers/probe-endpoint.ts ─────────────────────────────────────────

pub const PROBE_CSHARP: &str = "```csharp\npublic static class LanternTally\n{\n    public static int CountLit(int[] a) { var n = 0; foreach (var v in a) if (v > 0) n++; return n; }\n}\n```";

pub const PROBE_ARGUMENTS: &str = r#"{"bed":"north","plants":12,"temperature":21.5,"watered":true,"soil":"damp","tags":["herbs"],"readings":[{"sensor":"s1","values":[1.5,2],"samples":[3]}],"observer":{"name":"Ada","shift":2}}"#;

pub const PROBE_SUMMARY: &str = r#"{"bed":"north","plants":12,"dry":false}"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Answers,
    Tool,
    Closing,
    Structured,
    Csharp,
}

#[derive(Clone, Default)]
pub struct FakeReply {
    pub status: Option<u16>,
    pub error: Option<String>,
    pub text: Option<String>,
    pub tool_arguments: Option<String>,
    pub finish: Option<String>,
}

impl FakeReply {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
            ..Self::default()
        }
    }

    pub fn tool(arguments: impl Into<String>) -> Self {
        Self {
            tool_arguments: Some(arguments.into()),
            ..Self::default()
        }
    }

    pub fn refused(status: u16, error: impl Into<String>) -> Self {
        Self {
            status: Some(status),
            error: Some(error.into()),
            ..Self::default()
        }
    }

    pub fn finishing(mut self, finish: &str) -> Self {
        self.finish = Some(finish.to_owned());
        self
    }
}

pub type Behave = dyn Fn(Step, &Value) -> Option<FakeReply>;

/// `"key" in body`.
pub fn has(body: &Value, key: &str) -> bool {
    body.get(key).is_some()
}

fn text_of(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .map(sb_js::JsString::to_string_lossy)
        .unwrap_or_default()
}

fn step_of(body: &Value) -> Step {
    // The Responses API has no `messages`.
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |m| m.to_vec());
    if messages.iter().any(|m| text_of(m.get("role")) == "tool") {
        return Step::Closing;
    }
    if has(body, "tools") {
        return Step::Tool;
    }
    let last = messages
        .last()
        .and_then(|m| m.get("content"))
        .map_or_else(|| "\"\"".to_owned(), |c| json::stringify(c).unwrap());
    if last.contains("JSON object") {
        Step::Structured
    } else if last.contains("C# static class") {
        Step::Csharp
    } else {
        Step::Answers
    }
}

fn passing(step: Step) -> FakeReply {
    match step {
        Step::Answers => FakeReply::text("ready"),
        Step::Tool => FakeReply::tool(PROBE_ARGUMENTS),
        Step::Closing => FakeReply::text("Recorded."),
        Step::Structured => FakeReply::text(PROBE_SUMMARY),
        Step::Csharp => FakeReply::text(PROBE_CSHARP),
    }
}

fn quoted(text: &str) -> String {
    json::stringify(&Value::from(text)).unwrap()
}

pub struct Endpoint {
    behave: Box<Behave>,
    /// The bodies sent, in order.
    pub bodies: RefCell<Vec<Value>>,
}

struct Once(RefCell<VecDeque<Vec<u8>>>);

fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

impl BodyStream for Once {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        settled(Ok(self.0.borrow_mut().pop_front()))
    }
    fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.0.borrow_mut().clear();
        settled(Ok(()))
    }
}

impl Fetch for Endpoint {
    fn fetch(&self, _: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let body = match &init.body {
            Some(sb_security::security::browser_security::FetchBody::Text(body)) => {
                json::parse(body).unwrap()
            }
            _ => Value::Null,
        };
        self.bodies.borrow_mut().push(body.clone());
        let step = step_of(&body);
        let reply = (self.behave)(step, &body).unwrap_or_else(|| passing(step));
        let (status, answer) = match reply.status.filter(|s| *s >= 400) {
            Some(status) => (
                status,
                format!(
                    r#"{{"error":{{"message":{}}}}}"#,
                    quoted(reply.error.as_deref().unwrap_or("refused"))
                ),
            ),
            None => {
                let calls = reply.tool_arguments.as_deref().map(|arguments| {
                    format!(
                        r#","tool_calls":[{{"id":"call-1","type":"function","function":{{"name":"record_greenhouse_reading","arguments":{}}}}}]"#,
                        quoted(arguments)
                    )
                });
                let finish = reply.finish.clone().unwrap_or_else(|| {
                    if calls.is_some() {
                        "tool_calls"
                    } else {
                        "stop"
                    }
                    .to_owned()
                });
                (
                    200,
                    format!(
                        r#"{{"choices":[{{"index":0,"message":{{"role":"assistant","content":{}{}}},"finish_reason":{}}}],"usage":{{"prompt_tokens":10,"completion_tokens":10,"total_tokens":20}}}}"#,
                        quoted(reply.text.as_deref().unwrap_or("")),
                        calls.unwrap_or_default(),
                        quoted(&finish)
                    ),
                )
            }
        };
        let stream = Rc::new(Once(RefCell::new(VecDeque::from([answer.into_bytes()]))));
        settled(Ok(Response::new(
            f64::from(status),
            Headers::new(),
            Some(stream as Rc<dyn BodyStream>),
        )))
    }
}

pub fn endpoint(behave: impl Fn(Step, &Value) -> Option<FakeReply> + 'static) -> Rc<Endpoint> {
    Rc::new(Endpoint {
        behave: Box::new(behave),
        bodies: RefCell::default(),
    })
}

/// A `codex` CLI that answers its version.
struct Codex;

impl SpawnSync for Codex {
    fn spawn_sync(
        &self,
        _: &str,
        _: &[&str],
        _: SyncOptions,
    ) -> Result<SyncResult, sb_contracts::AppError> {
        Ok(SyncResult {
            status: Some(0),
            stdout: Some("codex-cli 0.150.0\n".to_owned()),
            ..SyncResult::default()
        })
    }
}

/// The provider's world: this `fetch`, no login files, no real process.
pub fn deps(http: &Rc<Endpoint>, env: &[(&str, &str)]) -> ProviderDeps {
    ProviderDeps {
        http: http.clone(),
        env: [
            ("HOME", "/nonexistent-w3-prv4"),
            ("CODEX_HOME", "/nonexistent-w3-prv4"),
        ]
        .iter()
        .chain(env)
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect::<sb_log::runtime_paths::Env>()
        .into(),
        spawn_sync: Rc::new(Codex),
    }
}
