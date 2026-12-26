//! Reading the recorded inputs and writing results in the original's member order.

use std::cell::Cell;

use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::providers::provider_core_interface::{ProviderCapabilities, TokenUsage};
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_replay::to_number;

pub fn run_case<T: Clone + 'static>(future: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(future).unwrap()
}

pub fn at<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(const { &Value::Undefined })
}

/// A member that is there: not absent, `null` or `undefined`.
pub fn present<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|v| {
        !matches!(v, Value::Null | Value::Undefined)
            && v.get("$js")
                .and_then(Value::as_str)
                .map(|s| *s == "undefined")
                != Some(true)
    })
}

pub fn js(v: &Value, key: &str) -> Option<JsString> {
    present(v, key).map(|v| v.as_str().unwrap().clone())
}

pub fn text(v: &Value, key: &str) -> String {
    js(v, key).unwrap_or_default().to_string_lossy()
}

pub fn opt_text(v: &Value, key: &str) -> Option<String> {
    present(v, key).map(|_| text(v, key))
}

pub fn num(v: &Value, key: &str) -> f64 {
    to_number(at(v, key))
}

pub fn opt_num(v: &Value, key: &str) -> Option<f64> {
    present(v, key).map(to_number)
}

pub fn opt_flag(v: &Value, key: &str) -> Option<bool> {
    present(v, key).and_then(Value::as_bool)
}

pub fn flag(v: &Value, key: &str) -> bool {
    opt_flag(v, key).unwrap_or(false)
}

pub fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    present(v, key)
        .and_then(Value::as_array)
        .unwrap_or_default()
}

/// An object of the members that are there.
#[derive(Default)]
pub struct Out(Object);

impl Out {
    pub fn set(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.0.insert(key, value);
        self
    }

    pub fn opt(self, key: &str, value: Option<impl Into<Value>>) -> Self {
        match value {
            Some(value) => self.set(key, value),
            None => self,
        }
    }

    pub fn done(self) -> Value {
        Value::Object(self.0)
    }
}

pub fn out() -> Out {
    Out::default()
}

pub fn array<T>(items: impl IntoIterator<Item = T>) -> Value
where
    T: Into<Value>,
{
    Value::Array(items.into_iter().map(Into::into).collect())
}

pub fn json(value: &Value) -> String {
    stringify(value).unwrap()
}

/// The log lines since the last call.
pub fn logs(from: &Cell<usize>) -> Value {
    let all = sb_log::get_log_ring_buffer();
    let fresh: Vec<Value> = all
        .iter()
        .skip(from.get())
        .map(|e| {
            let meta = Value::Object(e.meta.clone().unwrap_or_default());
            let mut line = JsString::from(format!("{}|", e.level.name()));
            line.push(&e.message);
            line.push_str("|");
            line.push_str(&json(&meta));
            Value::String(line)
        })
        .collect();
    from.set(all.len());
    Value::Array(fresh)
}

pub fn task(v: &Value) -> TaskClassification {
    TaskClassification {
        r#type: TaskType::parse(&text(v, "type")).unwrap(),
        complexity: TaskComplexity::parse(&text(v, "complexity")).unwrap(),
        criticality: TaskCriticality::parse(&text(v, "criticality")).unwrap(),
    }
}

pub fn task_out(task: TaskClassification) -> Value {
    out()
        .set("type", task.r#type.as_str())
        .set("complexity", task.complexity.as_str())
        .set("criticality", task.criticality.as_str())
        .done()
}

pub fn capabilities(v: &Value) -> ProviderCapabilities {
    ProviderCapabilities {
        max_tokens: opt_num(v, "maxTokens").unwrap_or(0.0),
        streaming: flag(v, "streaming"),
        structured_streaming: flag(v, "structuredStreaming"),
        tool_calling: flag(v, "toolCalling"),
        vision: flag(v, "vision"),
        system_prompt: flag(v, "systemPrompt"),
        context_window: opt_num(v, "contextWindow"),
        thinking_supported: opt_flag(v, "thinkingSupported"),
        structured_output: None,
        reasoning_effort: None,
        first_response_timeout_ms: None,
        special_features: present(v, "specialFeatures").map(|_| {
            list(v, "specialFeatures")
                .iter()
                .map(|f| f.as_str().unwrap().to_string_lossy())
                .collect()
        }),
    }
}

pub fn usage(v: &Value) -> TokenUsage {
    TokenUsage {
        input_tokens: num(v, "inputTokens"),
        output_tokens: num(v, "outputTokens"),
        total_tokens: num(v, "totalTokens"),
        cache_creation_input_tokens: opt_num(v, "cacheCreationInputTokens"),
        cache_read_input_tokens: opt_num(v, "cacheReadInputTokens"),
        cache_read_field: None,
    }
}
