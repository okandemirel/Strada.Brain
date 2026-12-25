//! `agents/providers/openai-compat.ts`.

use sb_contracts::agents::providers::provider_core_interface::{TokenUsage, ToolDefinition};
use sb_js::JsString;
use sb_js::json::Value;

use super::jsv::{self, opt};

/// The tools in the OpenAI function-calling format; `None` for no tools.
pub fn convert_tool_definitions(tools: &[ToolDefinition]) -> Option<Value> {
    if tools.is_empty() {
        return None;
    }
    Some(Value::Array(
        tools
            .iter()
            .map(|tool| {
                jsv::value([
                    ("type", "function".into()),
                    (
                        "function",
                        jsv::value([
                            ("name", tool.name.clone().into()),
                            ("description", tool.description.clone().into()),
                            ("parameters", tool.input_schema.clone().into()),
                        ]),
                    ),
                ])
            })
            .collect(),
    ))
}

/// The key of a `Map` entry: `index` as the chunk states it, compared as `Map` compares.
#[derive(Clone, Debug, PartialEq)]
enum CallKey {
    Number(f64),
    Text(JsString),
    Bool(bool),
    /// An object: every one is its own key.
    Fresh(usize),
}

fn call_key(index: Option<&Value>, fresh: usize) -> CallKey {
    match jsv::present(index) {
        None => CallKey::Number(0.0),
        Some(Value::Number(n)) => CallKey::Number(*n),
        Some(Value::String(s)) => CallKey::Text(s.clone()),
        Some(Value::Bool(b)) => CallKey::Bool(*b),
        Some(_) => CallKey::Fresh(fresh),
    }
}

/// A tool call as a chat-completions stream builds it up.
#[derive(Clone, Debug, Default)]
pub struct StreamedToolCall {
    /// `None` while the empty string the original starts with stands.
    pub id: Option<Value>,
    pub name: Option<Value>,
    pub arguments: JsString,
}

/// The calls of one stream, by index, in the order first seen.
#[derive(Debug, Default)]
pub struct ToolCallAccumulator {
    calls: Vec<(CallKey, StreamedToolCall)>,
    fresh: usize,
}

impl ToolCallAccumulator {
    /// The entry of `index`, made when there is none.
    pub(crate) fn entry(&mut self, index: Option<&Value>) -> &mut StreamedToolCall {
        let at = self.slot(index);
        self.at(at)
    }

    pub(crate) fn at(&mut self, slot: usize) -> &mut StreamedToolCall {
        &mut self.calls[slot].1
    }

    /// Where the entry of `index` stands.
    pub(crate) fn slot(&mut self, index: Option<&Value>) -> usize {
        self.fresh += 1;
        let key = call_key(index, self.fresh);
        match self.calls.iter().position(|(k, _)| *k == key) {
            Some(at) => at,
            None => {
                self.calls.push((key, StreamedToolCall::default()));
                self.calls.len() - 1
            }
        }
    }

    /// `accumulateToolCallDeltas`: one chunk's `delta.tool_calls`. Fails where a delta is
    /// `null`, with what was added before it kept.
    pub fn add(&mut self, deltas: &[Value]) -> Result<(), sb_contracts::AppError> {
        for tc in deltas {
            let index = jsv::prop(Some(tc), "index")?;
            let call = self.entry(index);
            take_identity(call, tc);
        }
        Ok(())
    }

    /// The calls with a truthy id, each with its slot.
    pub(crate) fn finished_with_slots(self) -> Vec<(usize, StreamedToolCall)> {
        self.calls
            .into_iter()
            .enumerate()
            .map(|(slot, (_, call))| (slot, call))
            .filter(|(_, call)| jsv::truthy(call.id.as_ref()))
            .collect()
    }
}

/// The `id`, `function.name` and `function.arguments` of a delta, where truthy.
pub(crate) fn take_identity(call: &mut StreamedToolCall, tc: &Value) {
    let id = opt(Some(tc), "id");
    if jsv::truthy(id) {
        call.id = id.cloned();
    }
    let function = opt(Some(tc), "function");
    let name = opt(function, "name");
    if jsv::truthy(name) {
        call.name = name.cloned();
    }
    let arguments = opt(function, "arguments");
    if let Some(arguments) = arguments.filter(|a| jsv::truthy(Some(a))) {
        call.arguments.push(&jsv::text_of(arguments));
    }
}

const OPENAI_CACHE_FIELD: &str = "prompt_tokens_details.cached_tokens";
const DEEPSEEK_CACHE_FIELD: &str = "prompt_cache_hit_tokens";

fn token_count(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_number)
        .filter(|n| n.is_finite() && *n >= 0.0)
}

/// The prefix-cache share a usage block states, spread into `into`.
pub fn prompt_cache_usage(usage: Option<&Value>, into: &mut TokenUsage) {
    let openai = token_count(opt(opt(usage, "prompt_tokens_details"), "cached_tokens"));
    let deepseek = token_count(opt(usage, "prompt_cache_hit_tokens"));
    let fields: Vec<&str> = [
        openai.map(|_| OPENAI_CACHE_FIELD),
        deepseek.map(|_| DEEPSEEK_CACHE_FIELD),
    ]
    .into_iter()
    .flatten()
    .collect();
    if fields.is_empty() {
        return;
    }
    let cached = match openai {
        Some(n) if n > 0.0 => n,
        _ => deepseek.or(openai).unwrap_or(0.0),
    };
    into.cache_read_input_tokens = Some(cached);
    into.cache_read_field = Some(fields.join("+"));
}
