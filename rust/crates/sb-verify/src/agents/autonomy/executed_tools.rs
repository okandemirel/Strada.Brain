//! `agents/autonomy/executed-tools.ts`: the calls a tool result stands for.

use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_js::json::{Object, Value, parse_js};
use sb_js::{DepthGuard, JsString, template_string};

use super::constants::{OTHER_TREE_NOTE_PREFIX, is_verification_tool_name};

#[derive(Clone, Debug, PartialEq)]
pub struct ExecutedToolCall {
    pub tool_name: String,
    pub input: Object,
    pub is_error: bool,
    pub output: JsString,
}

/// One operation's outcome, as the batch document reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchOutcome {
    pub tool: String,
    pub success: bool,
    pub output: JsString,
}

/// The metadata key a batch's outcomes travel under.
pub const BATCH_OUTCOMES_KEY: &str = "batchOutcomes";

fn text_of(value: Option<&Value>) -> Option<JsString> {
    value.and_then(Value::as_str).cloned()
}

pub fn parse_batch_results(content: &JsString) -> Option<Vec<BatchOutcome>> {
    if sb_js::trim_units(content.units()).is_empty() {
        return None;
    }
    let parsed = parse_js(content).ok()?;
    let results = parsed.as_object()?.get("results")?.as_array()?;
    Some(
        results
            .iter()
            .filter_map(Value::as_object)
            .map(|entry| BatchOutcome {
                tool: text_of(entry.get("tool")).map_or_else(String::new, |t| t.to_string_lossy()),
                success: entry.get("success") == Some(&Value::Bool(true)),
                output: text_of(entry.get("content"))
                    .or_else(|| text_of(entry.get("error")))
                    .unwrap_or_default(),
            })
            .collect(),
    )
}

/// JavaScript's truthiness.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Undefined | Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => *n != 0.0 && !n.is_nan(),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// The outcomes the metadata carries, read as the original reads them: as they are.
fn carried(value: &Value) -> Vec<BatchOutcome> {
    let entries = value.as_array().unwrap_or_default();
    entries
        .iter()
        .map(|entry| BatchOutcome {
            tool: text_of(entry.get("tool")).map_or_else(String::new, |t| t.to_string_lossy()),
            success: truthy(entry.get("success")),
            output: match entry.get("output") {
                Some(Value::String(s)) => s.clone(),
                None | Some(Value::Undefined | Value::Null) => JsString::new(),
                Some(other) => template_string(other, &mut DepthGuard::new(64))
                    .map_or_else(|_| JsString::new(), |s| JsString::from(s.as_str())),
            },
        })
        .collect()
}

/// The calls a tool result stands for, as the verification trackers count them. A verifier that
/// answered about another tree verified nothing of this run's.
pub fn expand_executed_tool_calls(
    tool_name: &str,
    input: &Object,
    result: &ToolResult,
) -> Vec<ExecutedToolCall> {
    let note: Vec<u16> = OTHER_TREE_NOTE_PREFIX.encode_utf16().collect();
    let mut calls = every_executed_call(tool_name, input, result);
    calls.retain(|call| {
        !(is_verification_tool_name(&call.tool_name) && call.output.units().starts_with(&note))
    });
    calls
}

fn every_executed_call(
    tool_name: &str,
    input: &Object,
    result: &ToolResult,
) -> Vec<ExecutedToolCall> {
    let whole = || {
        vec![ExecutedToolCall {
            tool_name: tool_name.to_owned(),
            input: input.clone(),
            is_error: result.is_error.unwrap_or(false),
            output: result.content.clone(),
        }]
    };
    if tool_name != "batch_execute" {
        return whole();
    }
    let operations = parse_batch_operations(input);
    let results = match result
        .metadata
        .as_ref()
        .and_then(|m| m.get(BATCH_OUTCOMES_KEY))
    {
        None | Some(Value::Undefined | Value::Null) => parse_batch_results(&result.content),
        Some(value) => Some(carried(value)),
    };
    let Some(results) = results.filter(|r| !operations.is_empty() && !r.is_empty()) else {
        return whole();
    };
    operations
        .into_iter()
        .zip(results)
        .map(|((tool_name, input), outcome)| ExecutedToolCall {
            tool_name,
            input,
            is_error: !outcome.success,
            output: outcome.output,
        })
        .collect()
}

fn parse_batch_operations(input: &Object) -> Vec<(String, Object)> {
    let Some(operations) = input.get("operations").and_then(Value::as_array) else {
        return Vec::new();
    };
    operations
        .iter()
        .filter_map(|operation| {
            let operation = operation.as_object()?;
            let tool = operation.get("tool")?.as_str()?.to_string_lossy();
            let input = operation.get("input").and_then(Value::as_object);
            Some((tool, input.cloned().unwrap_or_default()))
        })
        .collect()
}
