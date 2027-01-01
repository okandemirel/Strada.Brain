//! The provider of the scenarios: a chat answer, the model list, and one vector for every text,
//! so that what is remembered is alike.

use std::sync::{Arc, Mutex, PoisonError};

use sb_js::json::{self, Value};
use sb_replay::sink::{Reply, Request, Responder};

use super::world::quoted;

/// What the chat requests are answered with from here on.
#[derive(Default)]
pub struct Plan {
    /// This many answers are HTTP 500 first.
    pub fail: usize,
    /// Every answer asks for a tool instead.
    pub tool: bool,
}

pub type Shared = Arc<Mutex<Plan>>;

fn chat(text: &str) -> Reply {
    let message = format!(r#"{{"role":"assistant","content":{}}}"#, quoted(text));
    Reply::json(
        200,
        &format!(
            r#"{{"id":"c1","object":"chat.completion","model":"invented-model","choices":[{{"index":0,"message":{message},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":10,"completion_tokens":3,"total_tokens":13}},"message":{message},"done":true}}"#
        ),
    )
}

const TOOL: &str = r#"{"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"list_directory","arguments":{"path":"Assets"}}}]},"done":true,"prompt_eval_count":10,"eval_count":3}"#;

/// A vector near every other one, and as near as the text makes it: two sides rank what is
/// alike by what is in it, never by the rounding of equal scores.
fn vector(text: &str) -> String {
    let mut state = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    let numbers: Vec<String> = (0..768)
        .map(|i| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            format!("0.{}{:02}", 1 + i % 7, (state >> 33) % 100)
        })
        .collect();
    format!("[{}]", numbers.join(","))
}

fn embeddings(request: &Request) -> Reply {
    let body = json::parse(&String::from_utf8_lossy(&request.body)).ok();
    let text_of = |v: &Value| v.as_str().map(|s| s.to_string_lossy()).unwrap_or_default();
    let texts: Option<Vec<String>> = body
        .as_ref()
        .and_then(|v| v.get("input").and_then(Value::as_array))
        .map(|all| all.iter().map(text_of).collect());
    let one = vector(
        &body
            .as_ref()
            .and_then(|v| v.get("prompt"))
            .map(text_of)
            .unwrap_or_default(),
    );
    Reply::json(
        200,
        &match texts {
            Some(texts) => format!(
                r#"{{"embeddings":[{}],"prompt_eval_count":3}}"#,
                texts
                    .iter()
                    .map(|t| vector(t))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            None => format!(r#"{{"embedding":{one},"embeddings":[{one}]}}"#),
        },
    )
}

pub fn responder(plan: &Shared) -> impl Fn() -> Responder + 'static {
    let plan = Arc::clone(plan);
    move || {
        let plan = Arc::clone(&plan);
        Box::new(move |request: &Request| {
            if request.target.contains("embed") {
                return Some(embeddings(request));
            }
            if !request.target.contains("chat") {
                let models =
                    r#"{"models":[{"name":"invented-model"}],"data":[{"id":"invented-model"}]}"#;
                return Some(Reply::json(200, models));
            }
            let mut plan = plan.lock().unwrap_or_else(PoisonError::into_inner);
            if plan.fail > 0 {
                plan.fail -= 1;
                return Some(Reply::json(500, r#"{"error":"the model is away"}"#));
            }
            if plan.tool {
                return Some(Reply::json(200, TOOL));
            }
            Some(chat("Recorded reply."))
        })
    }
}
