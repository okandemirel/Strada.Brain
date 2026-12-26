//! Stage 1: shorten old tool results, keeping the blocks so that pairing survives.

use std::rc::Rc;

use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString, len16};

use crate::agents::message::{
    Message, cannot_read, content, is, members_of, nullish, property, spread,
};

use super::super::model::{
    MessageGroup, MessageGroupKind, blocks, string_of, stringified, tool_calls_of,
};

/// Kept verbatim at the head of a compacted tool result or tool-input string.
const PREVIEW_CHARS: usize = 200;

fn compacted_text(text: &JsString) -> JsString {
    if text.len() <= PREVIEW_CHARS + 100 {
        return text.clone();
    }
    let mut out = text.slice(0, Some(PREVIEW_CHARS as i64));
    out.push_str(&format!("… [compacted, {} chars]", text.len()));
    out
}

fn json_length(value: &Value) -> Result<usize, JsError> {
    Ok(stringified(value)?.map_or(0, |s| len16(&s)))
}

/// Shorten a tool call's input while keeping it an object: long strings keep their head, large
/// nested values are replaced by a marker.
pub(in super::super) fn compact_tool_input(input: &Value) -> Result<Value, JsError> {
    let Value::Object(object) = input else {
        return Ok(input.clone());
    };
    if json_length(input)? <= PREVIEW_CHARS + 100 {
        return Ok(input.clone());
    }
    let mut out = Object::new();
    for (key, value) in object.iter() {
        let shortened = match value {
            Value::String(text) => Value::String(compacted_text(text)),
            Value::Object(_) | Value::Array(_) if json_length(value)? > PREVIEW_CHARS => {
                "[compacted]".into()
            }
            other => other.clone(),
        };
        // Assigned, not defined: this key sets the prototype and is no member.
        if key == "__proto__" {
            continue;
        }
        out.insert(key.clone(), shortened);
    }
    Ok(Value::Object(out))
}

/// `{ ...msg, tool_calls: calls.map((tc) => ({ ...tc, input: change(tc.input) })) }`.
pub(in super::super) fn with_call_inputs(
    message: &Message,
    change: impl Fn(&Value) -> Result<Value, JsError>,
) -> Result<Message, JsError> {
    let calls = tool_calls_of(message)?;
    if calls.is_empty() {
        return Ok(message.clone());
    }
    let calls = calls
        .iter()
        .map(|call| {
            let input = change(property(call, "input"))?;
            Ok(Value::Object(spread(&members_of(call), "input", input)))
        })
        .collect::<Result<Vec<_>, JsError>>()?;
    Ok(Rc::new(spread(message, "tool_calls", Value::Array(calls))))
}

fn compact_block(block: &Value) -> Result<Value, JsError> {
    if nullish(block) {
        return Err(cannot_read(block, "type"));
    }
    let Some(object) = block.as_object() else {
        return Ok(block.clone());
    };
    if is(block, "type", "tool_result") {
        let held = property(block, "content");
        let text = match held {
            Value::String(text) => text.clone(),
            other => match stringified(other)? {
                Some(text) => text.into(),
                None => string_of(other)?.clone(),
            },
        };
        let text = Value::String(compacted_text(&text));
        return Ok(Value::Object(spread(object, "content", text)));
    }
    if is(block, "type", "tool_use") {
        let input = compact_tool_input(property(block, "input"))?;
        return Ok(Value::Object(spread(object, "input", input)));
    }
    Ok(block.clone())
}

/// Shorten an old tool group: what was called stays, the payloads shrink.
fn compact_tool_group(messages: &[Message]) -> Result<Vec<Message>, JsError> {
    messages
        .iter()
        .map(|message| {
            let with_calls = with_call_inputs(message, compact_tool_input)?;
            if matches!(content(&with_calls), Value::String(_)) {
                return Ok(with_calls);
            }
            let compacted = blocks(&with_calls, "map")?
                .iter()
                .map(compact_block)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Rc::new(spread(
                &with_calls,
                "content",
                Value::Array(compacted),
            )))
        })
        .collect()
}

/// The two newest tool groups stay as they are.
pub(in super::super) fn tool_result_compaction(
    groups: Vec<MessageGroup>,
) -> Result<Vec<MessageGroup>, JsError> {
    let mut older = groups
        .iter()
        .filter(|g| g.kind == MessageGroupKind::ToolCall)
        .count()
        .saturating_sub(2);
    groups
        .into_iter()
        .map(|mut group| {
            if group.kind == MessageGroupKind::ToolCall && older > 0 {
                older -= 1;
                group.messages = compact_tool_group(&group.messages)?;
            }
            Ok(group)
        })
        .collect()
}
