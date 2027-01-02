//! The provider both sides talk to: chat answers scripted by the last message, and embeddings
//! either counted here or asked of a real Ollama.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use sb_js::json::{self, Value};
use sb_replay::sink::{Reply, Request, Responder};

use super::world::quoted;

/// The size of `all-minilm`.
pub const DIMENSIONS: usize = 384;

/// The words of a text, each counted in one place: near texts get near vectors, and the same
/// text the same vector on every machine.
pub fn vector(text: &str) -> Vec<f64> {
    let mut counts = vec![0.0f64; DIMENSIONS];
    let lower = text.to_ascii_lowercase();
    for word in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
        if word.is_empty() {
            continue;
        }
        let place = word.bytes().fold(0x811c_9dc5u32, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
        });
        if let Some(count) = counts.get_mut(place as usize % DIMENSIONS) {
            *count += 1.0;
        }
    }
    let norm = counts.iter().map(|c| c * c).sum::<f64>().sqrt().max(1.0);
    counts.iter().map(|c| c / norm).collect()
}

pub fn numbers(vector: &[f64]) -> Value {
    Value::Array(vector.iter().map(|v| Value::from(*v)).collect())
}

/// `/api/embed` and `/api/embeddings` as Ollama answers them.
fn counted(request: &Request) -> Option<Reply> {
    let body = json::parse(&String::from_utf8_lossy(&request.body)).ok()?;
    let text = |v: &Value| v.as_str().map(|s| s.to_string_lossy()).unwrap_or_default();
    let reply = if request.target.ends_with("/api/embed") {
        let inputs = match body.get("input") {
            Some(Value::Array(all)) => all.iter().map(text).collect(),
            Some(one) => vec![text(one)],
            None => Vec::new(),
        };
        let all = inputs.iter().map(|i| numbers(&vector(i))).collect();
        sb_replay::object([
            ("embeddings", Value::Array(all)),
            ("prompt_eval_count", Value::from(inputs.len() as f64)),
        ])
    } else {
        let prompt = body.get("prompt").map(text).unwrap_or_default();
        sb_replay::object([("embedding", numbers(&vector(&prompt)))])
    };
    Some(Reply::json(200, &json::stringify(&reply).unwrap()))
}

/// The request handed to the Ollama at `at`, and its answer. HTTP/1.0, so that the answer ends
/// with the connection and is not chunked.
fn forwarded(at: &str, request: &Request) -> Option<Reply> {
    let mut stream = TcpStream::connect(at).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(120)))
        .ok()?;
    let head = format!(
        "{} {} HTTP/1.0\r\nhost: {at}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
        request.method,
        request.target,
        request.body.len()
    );
    stream.write_all(head.as_bytes()).ok()?;
    stream.write_all(&request.body).ok()?;
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).ok()?;
    let text = String::from_utf8_lossy(&answer);
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head.split(' ').nth(1)?.parse().ok()?;
    Some(Reply::json(status, body))
}

/// One text's vector from the Ollama at `at`.
pub fn embedded(at: &str, text: &str) -> Value {
    let body = sb_replay::object([
        ("model", Value::from("all-minilm")),
        ("input", Value::Array(vec![Value::from(text)])),
    ]);
    let request = Request {
        method: "POST".to_owned(),
        target: "/api/embed".to_owned(),
        headers: Vec::new(),
        body: json::stringify(&body).unwrap().into_bytes(),
        scripted: false,
        rejected: None,
    };
    let reply = forwarded(at, &request).expect("Ollama answers");
    let sb_replay::sink::Body::Whole(bytes) = reply.body else {
        panic!("a whole answer");
    };
    let answer = json::parse(&String::from_utf8_lossy(&bytes)).unwrap();
    match answer.get("embeddings") {
        Some(Value::Array(all)) => all.first().cloned().expect("a vector"),
        other => panic!("no embeddings: {other:?}"),
    }
}

/// A tool call the model makes: when the last message is a user's that holds `mark`.
pub type Call = (&'static str, &'static str, &'static str);

fn chat(request: &Request, calls: &[Call]) -> Option<Reply> {
    let body = json::parse(&String::from_utf8_lossy(&request.body)).ok()?;
    let all = match body.get("messages") {
        Some(Value::Array(all)) => all.to_vec(),
        _ => Vec::new(),
    };
    let field = |message: &Value, key: &str| {
        let held = message.get(key).and_then(Value::as_str);
        held.map(|s| s.to_string_lossy()).unwrap_or_default()
    };
    // The last thing said: the note the daemon puts behind it for each call is not it, and a
    // tool's result there says that the call was made.
    let said = all.iter().rev().find(|m| {
        field(m, "role") == "tool"
            || (field(m, "role") == "user" && !field(m, "content").starts_with("[Turn context"))
    });
    // A call that offers no tool (a planner's) is answered in words.
    let offers = matches!(body.get("tools"), Some(Value::Array(all)) if !all.is_empty());
    let call = said
        .filter(|m| offers && field(m, "role") == "user")
        .and_then(|m| {
            let content = field(m, "content");
            calls.iter().find(|(mark, _, _)| content.contains(mark))
        });
    let message = match call {
        Some((_, name, arguments)) => format!(
            r#"{{"role":"assistant","content":"","tool_calls":[{{"function":{{"name":{},"arguments":{arguments}}}}}]}}"#,
            quoted(name)
        ),
        None => r#"{"role":"assistant","content":"Recorded reply."}"#.to_owned(),
    };
    Some(Reply::json(
        200,
        &format!(
            r#"{{"model":"invented-model","message":{message},"done":true,"done_reason":"stop","prompt_eval_count":10,"eval_count":3}}"#
        ),
    ))
}

/// The responder of one script; `ollama` is where real embeddings come from.
pub fn provider(ollama: Option<String>, calls: &'static [Call]) -> impl Fn() -> Responder {
    move || {
        let ollama = ollama.clone();
        Box::new(move |request: &Request| {
            if request.target.contains("/api/embed") {
                match &ollama {
                    Some(at) => forwarded(at, request),
                    None => counted(request),
                }
            } else if request.target.contains("chat") {
                chat(request, calls)
            } else {
                Some(Reply::json(
                    200,
                    r#"{"models":[{"name":"invented-model"}]}"#,
                ))
            }
        })
    }
}
