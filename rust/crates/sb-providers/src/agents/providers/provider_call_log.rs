//! `agents/providers/provider-call-log.ts`: one log line per model call, wherever it is made.

use std::cell::RefCell;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{ProviderResponse, TokenUsage};
use sb_js::json::{self, Value};
use sb_js::{JsString, len16};
use sb_log::{Meta, get_logger};
use sb_rt::date_now;

/// The token fields of a call's log line, one shape for every call site. An absent count is
/// `undefined` there and is left out.
pub fn usage_fields(usage: Option<&TokenUsage>) -> Meta {
    let mut meta = Meta::new();
    if let Some(usage) = usage {
        meta.insert("inputTokens", usage.input_tokens);
        meta.insert("outputTokens", usage.output_tokens);
        if let Some(cached) = usage.cache_read_input_tokens {
            meta.insert("cachedInputTokens", cached);
        }
        if let Some(field) = &usage.cache_read_field {
            meta.insert("cacheField", field.as_str());
        }
    }
    meta
}

/// `JSON.stringify(value).length`; 0 where nothing can be measured.
fn json_len(value: &Value) -> usize {
    match value {
        Value::Undefined => 0,
        _ => json::stringify(value).map_or(0, |text| len16(&text)),
    }
}

/// `tools` as the original holds them: one object a tool.
pub fn tool_definition_chars(tools: Option<&[Value]>) -> usize {
    match tools {
        Some(tools) if !tools.is_empty() => json_len(&Value::Array(tools.to_vec())),
        _ => 0,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConversationChars {
    pub history_chars: usize,
    pub largest_message_chars: usize,
}

/// How much of the request the conversation is, and its largest message. Each item is one
/// message's `content`.
pub fn conversation_chars(contents: Option<&[Value]>) -> ConversationChars {
    let mut out = ConversationChars::default();
    for content in contents.unwrap_or_default() {
        let size = match content {
            Value::String(text) => text.len(),
            Value::Undefined | Value::Null => 0,
            other => json_len(other),
        };
        out.history_chars += size;
        out.largest_message_chars = out.largest_message_chars.max(size);
    }
    out
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TurnRequest<'a> {
    pub system_prompt: Option<&'a JsString>,
    /// One `content` per message.
    pub messages: Option<&'a [Value]>,
    pub tools: Option<&'a [Value]>,
    pub turn_context: Option<&'a JsString>,
}

/// What a worker turn's line says about the request it sent.
pub fn turn_request_fields(request: TurnRequest<'_>) -> Meta {
    let chars = conversation_chars(request.messages);
    let mut meta = Meta::new();
    let mut put = |key: &str, n: usize| meta.insert(key, n as f64);
    put(
        "promptChars",
        request.system_prompt.map_or(0, JsString::len),
    );
    put("messages", request.messages.map_or(0, <[Value]>::len));
    put("tools", request.tools.map_or(0, <[Value]>::len));
    put("toolChars", tool_definition_chars(request.tools));
    put(
        "turnContextChars",
        request.turn_context.map_or(0, JsString::len),
    );
    put("historyChars", chars.history_chars);
    put("largestMessageChars", chars.largest_message_chars);
    meta
}

const TURN_PACE_WINDOW: usize = 20;

thread_local! {
    static RECENT_TURN_MS: RefCell<Vec<f64>> = const { RefCell::new(Vec::new()) };
}

pub fn note_turn_duration(ms: f64) {
    if !ms.is_finite() || ms <= 0.0 {
        return;
    }
    RECENT_TURN_MS.with_borrow_mut(|recent| {
        recent.push(ms);
        if recent.len() > TURN_PACE_WINDOW {
            recent.remove(0);
        }
    });
}

/// Median duration of recent answered turns; `None` before any.
pub fn median_turn_ms() -> Option<f64> {
    let mut sorted = RECENT_TURN_MS.with_borrow(Clone::clone);
    sorted.sort_by(f64::total_cmp);
    sorted.get(sorted.len() / 2).copied()
}

/// The `response` or the `error` of a call.
pub enum ProviderCallOutcome<'a> {
    Response(&'a ProviderResponse),
    Error(&'a Thrown),
    Neither,
}

/// What was thrown.
#[derive(Clone, Debug)]
pub enum Thrown {
    Error(AppError),
    /// Something that is no `Error`.
    Value(Value),
}

/// What was thrown, readable.
pub fn describe_thrown(error: &Thrown) -> JsString {
    match error {
        Thrown::Error(error) => error.message.as_str().into(),
        Thrown::Value(Value::String(text)) => text.clone(),
        Thrown::Value(value @ (Value::Object(_) | Value::Array(_))) => match json::stringify(value)
        {
            Ok(text) => text.as_str().into(),
            Err(_) => "[object Object]".into(),
        },
        Thrown::Value(value) => crate::agents::providers::js_value::to_text(value),
    }
}

/// `provider`: its name.
pub fn log_provider_call(
    label: &str,
    provider: &str,
    started_at: f64,
    outcome: &ProviderCallOutcome<'_>,
    extra: Meta,
) -> Result<(), AppError> {
    let ms = date_now() - started_at;
    let logger = || get_logger().map_err(|e| AppError::new(e.to_string()));
    let mut meta = Meta::new();
    meta.insert("label", label);
    let message = match outcome {
        ProviderCallOutcome::Response(response) => {
            if label == "turn" {
                note_turn_duration(ms);
            }
            let served = response.served_by.as_ref();
            meta.insert(
                "provider",
                served.map_or(provider, |by| by.provider.as_str()),
            );
            if let Some(model) = served.and_then(|by| by.model.as_deref()) {
                meta.insert("model", model);
            }
            meta.insert("ms", ms);
            for (key, value) in usage_fields(response.usage.as_ref()).iter() {
                meta.insert(key.clone(), value.clone());
            }
            meta.insert("stopReason", response.stop_reason.as_str());
            meta.insert("toolCalls", response.tool_calls.len() as f64);
            "Provider call"
        }
        other => {
            meta.insert("provider", provider);
            meta.insert("ms", ms);
            let error = match other {
                ProviderCallOutcome::Error(error) => describe_thrown(error),
                _ => "undefined".into(),
            };
            meta.insert("error", error.slice(0, Some(1200)));
            "Provider call failed"
        }
    };
    for (key, value) in extra.iter() {
        meta.insert(key.clone(), value.clone());
    }
    logger()?
        .info(message, Some(meta))
        .map_err(|e| AppError::new(e.message))
}
