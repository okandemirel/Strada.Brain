//! `tests/helpers/probe-endpoint.ts`: a fake OpenAI-compatible endpoint that answers the model
//! probe. It is a [`Fetch`], which a test passes where the original stubs the global.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::{Object, Value, parse, stringify, truthy};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_rt::Task;
use sb_security::security::browser_security::FetchBody;

pub const PROBE_CSHARP: &str = "```csharp\npublic static class LanternTally\n{\n    public static int CountLit(int[] a) { var n = 0; foreach (var v in a) if (v > 0) n++; return n; }\n}\n```";

/// `PROBE_ARGUMENTS`.
pub fn probe_arguments() -> Value {
    let reading = object([
        ("sensor", "s1".into()),
        ("values", Value::Array(vec![1.5.into(), 2.0.into()])),
        ("samples", Value::Array(vec![3.0.into()])),
    ]);
    object([
        ("bed", "north".into()),
        ("plants", 12.0.into()),
        ("temperature", 21.5.into()),
        ("watered", true.into()),
        ("soil", "damp".into()),
        ("tags", Value::Array(vec!["herbs".into()])),
        ("readings", Value::Array(vec![reading])),
        (
            "observer",
            object([("name", "Ada".into()), ("shift", 2.0.into())]),
        ),
    ])
}

/// `PROBE_SUMMARY`.
pub const PROBE_SUMMARY: &str = r#"{"bed":"north","plants":12,"dry":false}"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeStep {
    Answers,
    Tool,
    Closing,
    Structured,
    Csharp,
}

impl ProbeStep {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Answers => "answers",
            Self::Tool => "tool",
            Self::Closing => "closing",
            Self::Structured => "structured",
            Self::Csharp => "csharp",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FakeReply {
    pub status: Option<f64>,
    pub error: Option<JsString>,
    pub text: Option<JsString>,
    pub tool_arguments: Option<Value>,
    pub finish: Option<JsString>,
}

/// `behave`: `None` leaves the step's passing reply.
pub type FakeBehaviour = Rc<dyn Fn(ProbeStep, &Value) -> Option<FakeReply>>;

fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    let mut out = Object::new();
    for (key, value) in entries {
        out.insert(key, value);
    }
    Value::Object(out)
}

fn cannot_read(value: Option<&Value>, property: &str) -> Thrown {
    let of = match value {
        Some(Value::Null) => "null",
        _ => "undefined",
    };
    Thrown::type_error(format!(
        "Cannot read properties of {of} (reading '{property}')"
    ))
}

fn step_of(body: &Value) -> Result<ProbeStep, Thrown> {
    if matches!(body, Value::Null) {
        return Err(cannot_read(Some(body), "messages"));
    }
    let messages = body.get("messages");
    let list = match messages {
        Some(Value::Array(list)) => list,
        None | Some(Value::Null) => return Err(cannot_read(messages, "some")),
        Some(_) => return Err(Thrown::type_error("messages.some is not a function")),
    };
    for message in list {
        if matches!(message, Value::Null) {
            return Err(cannot_read(Some(message), "role"));
        }
        if message.get("role").and_then(Value::as_str) == Some(&JsString::from("tool")) {
            return Ok(ProbeStep::Closing);
        }
    }
    if body.get("tools").is_some_and(truthy) {
        return Ok(ProbeStep::Tool);
    }
    let content = list
        .last()
        .and_then(|message| message.get("content"))
        .filter(|content| !matches!(content, Value::Null))
        .cloned()
        .unwrap_or_else(|| "".into());
    let last = stringify(&content).map_err(|e| Thrown::named("RangeError", e.message))?;
    Ok(if last.contains("JSON object") {
        ProbeStep::Structured
    } else if last.contains("C# static class") {
        ProbeStep::Csharp
    } else {
        ProbeStep::Answers
    })
}

fn passing(step: ProbeStep) -> FakeReply {
    let text = |text: &str| FakeReply {
        text: Some(text.into()),
        ..FakeReply::default()
    };
    match step {
        ProbeStep::Answers => text("ready"),
        ProbeStep::Tool => FakeReply {
            tool_arguments: Some(probe_arguments()),
            ..FakeReply::default()
        },
        ProbeStep::Closing => text("Recorded."),
        ProbeStep::Structured => text(PROBE_SUMMARY),
        ProbeStep::Csharp => text(PROBE_CSHARP),
    }
}

/// A body that is all there.
struct Whole(RefCell<Option<Vec<u8>>>, Cell<bool>);

impl BodyStream for Whole {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        let done = Task::pending();
        let chunk = self.0.borrow_mut().take();
        done.settle(Ok(chunk.filter(|_| !self.1.get())));
        done
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.1.set(true);
        let done = Task::pending();
        done.settle(Ok(()));
        done
    }
}

fn response(status: f64, content_type: &str, body: &Value) -> Result<Response, Thrown> {
    let text = stringify(body).map_err(|e| Thrown::named("RangeError", e.message))?;
    let mut headers = Headers::new();
    headers.push("content-type", content_type);
    let stream = Whole(RefCell::new(Some(text.into_bytes())), Cell::new(false));
    Ok(Response::new(status, headers, Some(Rc::new(stream))))
}

/// The stubbed `fetch`, and what it was sent.
pub struct FakeProbeEndpoint {
    behave: FakeBehaviour,
    bodies: RefCell<Vec<Value>>,
}

impl FakeProbeEndpoint {
    /// The bodies sent, in order.
    pub fn bodies(&self) -> Vec<Value> {
        self.bodies.borrow().clone()
    }

    fn answer(&self, init: &RequestInit) -> Result<Response, Thrown> {
        // `String(init?.body)`.
        let sent = match &init.body {
            None => "undefined".to_owned(),
            Some(FetchBody::Text(text)) => text.clone(),
            Some(FetchBody::Bytes(bytes)) => bytes
                .iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join(","),
        };
        let body = parse(&sent).map_err(|e| Thrown::named("SyntaxError", e.message))?;
        self.bodies.borrow_mut().push(body.clone());
        let step = step_of(&body)?;
        let reply = (self.behave)(step, &body).unwrap_or_else(|| passing(step));
        if let Some(status) = reply.status.filter(|status| *status >= 400.0) {
            // Web IDL's `unsigned short`: whole, and modulo 65536.
            let status = status.trunc() % 65_536.0;
            if !(200.0..600.0).contains(&status) {
                return Err(Thrown::named(
                    "RangeError",
                    "init[\"status\"] must be in the range of 200 to 599, inclusive.",
                ));
            }
            let message = reply.error.unwrap_or_else(|| "refused".into());
            let error = object([("error", object([("message", message.into())]))]);
            return response(status, "text/plain;charset=UTF-8", &error);
        }
        let tool_calls = match &reply.tool_arguments {
            None => None,
            Some(arguments) => {
                let arguments =
                    stringify(arguments).map_err(|e| Thrown::named("RangeError", e.message))?;
                Some(Value::Array(vec![object([
                    ("id", "call-1".into()),
                    ("type", "function".into()),
                    (
                        "function",
                        object([
                            ("name", "record_greenhouse_reading".into()),
                            ("arguments", arguments.into()),
                        ]),
                    ),
                ])]))
            }
        };
        let finish = reply.finish.unwrap_or_else(|| {
            if tool_calls.is_some() {
                "tool_calls".into()
            } else {
                "stop".into()
            }
        });
        let mut message = Object::new();
        message.insert("role", "assistant");
        message.insert("content", reply.text.unwrap_or_default());
        if let Some(tool_calls) = tool_calls {
            message.insert("tool_calls", tool_calls);
        }
        let answer = object([
            (
                "choices",
                Value::Array(vec![object([
                    ("index", 0.0.into()),
                    ("message", Value::Object(message)),
                    ("finish_reason", finish.into()),
                ])]),
            ),
            (
                "usage",
                object([
                    ("prompt_tokens", 10.0.into()),
                    ("completion_tokens", 10.0.into()),
                    ("total_tokens", 20.0.into()),
                ]),
            ),
        ]);
        response(200.0, "application/json", &answer)
    }
}

impl Fetch for FakeProbeEndpoint {
    fn fetch(&self, _url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let done = Task::pending();
        done.settle(self.answer(&init));
        done
    }
}

/// `behave` is `None` for the parameter's default.
pub fn fake_probe_endpoint(behave: Option<FakeBehaviour>) -> Rc<FakeProbeEndpoint> {
    Rc::new(FakeProbeEndpoint {
        behave: behave.unwrap_or_else(|| Rc::new(|_, _| None)),
        bodies: RefCell::default(),
    })
}
