//! What the replay tests of W7-TURN1 share: where the fixtures are and how their values read.
#![allow(dead_code, clippy::unwrap_used)]

use std::path::PathBuf;

use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ToolCall, ToolDefinition,
    ToolResult,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::tools::tool_core_interface::{ToolExecutionResult, ToolResultMetadata};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, assert_replay, to_number};

/// Replays `<name>.json` of the fixtures, then the same file of the folder in
/// `SB_HELD_OUT_TURN1`, if it is set.
pub fn replay_named(name: &str, mut run: impl FnMut(&Case) -> Outcome) {
    let mut paths = vec![
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sb-turn/W7-TURN1")
            .join(format!("{name}.json")),
    ];
    if let Some(dir) = std::env::var_os("SB_HELD_OUT_TURN1") {
        paths.push(PathBuf::from(dir).join(format!("{name}.json")));
    }
    for path in paths {
        let report = assert_replay(&path, &mut run);
        println!("{}: {report}", path.display());
    }
}

/// A recorded value with its `$js` objects turned back into what they stand for.
pub fn decode(v: &Value) -> Value {
    match v {
        Value::Object(o) => match v.get("$js") {
            Some(tag) if o.len() == 1 => match tag.as_str().map(JsString::to_string_lossy) {
                Some(t) if t == "undefined" => Value::Undefined,
                _ => Value::Number(to_number(v)),
            },
            _ => Value::Object(
                o.iter()
                    .map(|(k, v)| (k.clone(), decode(v)))
                    .collect::<Object>(),
            ),
        },
        Value::Array(items) => Value::Array(items.iter().map(decode).collect()),
        other => other.clone(),
    }
}

pub fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

pub fn string(v: &Value, key: &str) -> String {
    text(v, key).unwrap_or_default()
}

pub fn js(v: &Value, key: &str) -> Option<JsString> {
    v.get(key).and_then(Value::as_str).cloned()
}

pub fn num(v: &Value, key: &str) -> Option<f64> {
    v.get(key).map(to_number)
}

pub fn flag(v: &Value, key: &str) -> Option<bool> {
    v.get(key).and_then(|b| match b {
        Value::Bool(b) => Some(*b),
        _ => None,
    })
}

pub fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).unwrap_or_default()
}

pub fn texts(v: &Value, key: &str) -> Vec<JsString> {
    list(v, key)
        .iter()
        .filter_map(Value::as_str)
        .cloned()
        .collect()
}

pub fn object_of(v: &Value, key: &str) -> Object {
    match v.get(key) {
        Some(Value::Object(o)) => o.clone(),
        _ => Object::new(),
    }
}

/// An object of the properties that are there.
pub fn of(properties: Vec<(&str, Option<Value>)>) -> Value {
    Value::Object(
        properties
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| (k, v)))
            .collect::<Object>(),
    )
}

pub fn s(text: impl Into<JsString>) -> Value {
    Value::String(text.into())
}

pub fn strings(items: &[String]) -> Value {
    Value::Array(items.iter().map(|i| s(i.as_str())).collect())
}

pub fn metadata_of(v: &Value) -> Option<ToolResultMetadata> {
    let Some(Value::Object(o)) = v.get("metadata") else {
        return None;
    };
    let mut out = ToolResultMetadata::default();
    for (key, value) in o.iter() {
        match key.to_string_lossy().as_str() {
            "executionTimeMs" => out.execution_time_ms = Some(to_number(value)),
            "itemsAffected" => out.items_affected = Some(to_number(value)),
            "filesAffected" => {
                out.files_affected = Some(
                    value
                        .as_array()
                        .unwrap_or_default()
                        .iter()
                        .filter_map(Value::as_str)
                        .map(JsString::to_string_lossy)
                        .collect(),
                );
            }
            _ => {
                out.extra.insert(key.clone(), value.clone());
            }
        }
    }
    Some(out)
}

pub fn execution_result(v: &Value) -> ToolExecutionResult {
    ToolExecutionResult {
        content: js(v, "content").unwrap_or_default(),
        is_error: flag(v, "isError"),
        metadata: metadata_of(v),
    }
}

pub fn execution_result_value(r: &ToolExecutionResult) -> Value {
    let metadata = r.metadata.as_ref().map(|m| {
        let mut o = Object::new();
        if let Some(ms) = m.execution_time_ms {
            o.insert("executionTimeMs", Value::Number(ms));
        }
        if let Some(n) = m.items_affected {
            o.insert("itemsAffected", Value::Number(n));
        }
        if let Some(files) = &m.files_affected {
            o.insert("filesAffected", strings(files));
        }
        for (k, v) in m.extra.iter() {
            o.insert(k.clone(), v.clone());
        }
        Value::Object(o)
    });
    of(vec![
        ("content", Some(Value::String(r.content.clone()))),
        ("isError", r.is_error.map(Value::Bool)),
        ("metadata", metadata),
    ])
}

pub fn tool_call(v: &Value) -> ToolCall {
    ToolCall {
        id: string(v, "id").into(),
        name: string(v, "name").into(),
        input: object_of(v, "input").into(),
        provider_metadata: None,
    }
}

pub fn tool_result(v: &Value) -> ToolResult {
    ToolResult {
        tool_call_id: string(v, "toolCallId").into(),
        content: js(v, "content").unwrap_or_default(),
        is_error: flag(v, "isError"),
        metadata: match v.get("metadata") {
            Some(Value::Object(o)) => Some(o.clone()),
            _ => None,
        },
    }
}

pub fn tool_result_value(r: &ToolResult) -> Value {
    of(vec![
        ("toolCallId", Some(r.tool_call_id.clone())),
        ("content", Some(Value::String(r.content.clone()))),
        ("isError", r.is_error.map(Value::Bool)),
        ("metadata", r.metadata.clone().map(Value::Object)),
    ])
}

/// The log lines of the process's logger, as `level|message|meta`. The ring keeps 500: each
/// read ends in a marker line, and the next starts after it.
pub struct Logs(std::cell::Cell<usize>);

fn marker(n: usize) -> String {
    format!("replay marker {n}")
}

fn mark() -> usize {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    sb_log::get_logger_safe().debug(marker(n), None).unwrap();
    n
}

impl Logs {
    /// The logger must be there, at `debug`.
    pub fn new() -> Self {
        Logs(std::cell::Cell::new(mark()))
    }

    pub fn take(&self) -> Vec<String> {
        let all = sb_log::get_log_ring_buffer();
        let from = marker(self.0.get());
        let start = all
            .iter()
            .rposition(|e| e.message.to_string_lossy() == from)
            .unwrap();
        let lines = all[start + 1..]
            .iter()
            .map(|e| {
                let meta = Value::Object(e.meta.clone().unwrap_or_default());
                format!(
                    "{}|{}|{}",
                    e.level.name(),
                    e.message.to_string_lossy(),
                    sb_js::json::stringify(&meta).unwrap()
                )
            })
            .collect();
        self.0.set(mark());
        lines
    }
}

/// A provider with a name and no other use.
pub struct NamedOnly(pub String);

#[async_trait::async_trait(?Send)]
impl IAIProvider for NamedOnly {
    fn name(&self) -> String {
        self.0.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, sb_contracts::AppError> {
        Err(sb_contracts::AppError::new("no call was expected"))
    }
}

pub fn named(name: &str) -> std::rc::Rc<dyn IAIProvider> {
    std::rc::Rc::new(NamedOnly(name.to_owned()))
}
