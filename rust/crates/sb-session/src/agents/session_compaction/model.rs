//! The messages the pipeline works on, their token estimate and their grouping.

use sb_js::json::Value;
use sb_js::{JsError, JsString};
use sb_values::common::token_estimator::TokenBuckets;

use crate::agents::message::{
    Message, cannot_read, content, has_length, interpolated, is, member, nullish, property,
    role_is, type_error,
};

/// The deepest a value may nest where the original recurses over it.
pub(super) const DEPTH: usize = 5_000;

/// `msg.tool_calls` of an assistant message, `None` for the empty list the original takes when
/// there are none. A restored file can hold any value here.
fn raw_calls(message: &Message) -> Option<&Value> {
    Some(member(message, "tool_calls")).filter(|c| role_is(message, "assistant") && !nullish(c))
}

/// The calls a stage maps over; none where the original finds no length.
pub(super) fn tool_calls_of(message: &Message) -> Result<&[Value], JsError> {
    match raw_calls(message) {
        Some(Value::Array(calls)) => Ok(calls),
        Some(other) if has_length(other) => Err(type_error("calls.map is not a function")),
        _ => Ok(&[]),
    }
}

/// The content blocks of a message whose content is not a string.
pub(super) fn blocks<'a>(message: &'a Message, method: &str) -> Result<&'a [Value], JsError> {
    match content(message) {
        Value::Array(blocks) => Ok(blocks),
        other if nullish(other) => Err(cannot_read(other, method)),
        _ => Err(type_error(format!(
            "msg.content.{method} is not a function"
        ))),
    }
}

/// `JSON.stringify(value)`, which is `undefined` for `undefined`.
pub(super) fn stringified(value: &Value) -> Result<Option<String>, JsError> {
    if matches!(value, Value::Undefined) {
        return Ok(None);
    }
    sb_js::json::stringify(value).map(Some)
}

/// `buckets.addText(value)`.
fn add_text(value: &Value, buckets: &mut TokenBuckets) -> Result<(), JsError> {
    match value {
        Value::String(text) => buckets.add_text(&text.to_string_lossy()),
        other if nullish(other) => return Err(cannot_read(other, "length")),
        other if has_length(other) => return Err(type_error("text.charCodeAt is not a function")),
        _ => {}
    }
    Ok(())
}

/// Flat per-image cost. Providers bill an image by its pixels, never by its base64 length.
const IMAGE_TOKEN_ESTIMATE: f64 = 1_600.0;
/// Latin characters per token in the shared estimator.
const LATIN_CHARS_PER_TOKEN: f64 = 4.0;

fn block_into_buckets(
    block: &Value,
    buckets: &mut TokenBuckets,
    depth: usize,
) -> Result<(), JsError> {
    if nullish(block) {
        return Err(cannot_read(block, "type"));
    }
    if depth > DEPTH {
        return Err(crate::agents::message::stack_overflow());
    }
    if is(block, "type", "text") {
        add_text(property(block, "text"), buckets)?;
    } else if is(block, "type", "image") {
        buckets.add_latin_chars(IMAGE_TOKEN_ESTIMATE * LATIN_CHARS_PER_TOKEN);
    } else if is(block, "type", "tool_use") {
        let mut text = interpolated(property(block, "name"))?.to_string_lossy();
        match stringified(property(block, "input"))? {
            Some(input) => text.push_str(&input),
            None => text.push_str("undefined"),
        }
        buckets.add_text(&text);
    } else if is(block, "type", "tool_result") {
        match property(block, "content") {
            Value::String(text) => buckets.add_text(&text.to_string_lossy()),
            Value::Array(inner) => {
                for block in inner {
                    block_into_buckets(block, buckets, depth + 1)?;
                }
            }
            _ => return Err(type_error("block.content is not iterable")),
        }
    }
    Ok(())
}

fn message_into_buckets(message: &Message, buckets: &mut TokenBuckets) -> Result<(), JsError> {
    match content(message) {
        Value::String(text) => buckets.add_text(&text.to_string_lossy()),
        Value::Array(blocks) => {
            for block in blocks {
                block_into_buckets(block, buckets, 0)?;
            }
        }
        _ => return Err(type_error("msg.content is not iterable")),
    }
    // A file_write's whole file body is in its call's input.
    let calls = match raw_calls(message) {
        None => &[],
        Some(Value::Array(calls)) => calls.as_slice(),
        Some(Value::String(text)) => {
            // A character has neither a name nor an input.
            for _ in text.to_string_lossy().chars() {
                buckets.add_text("undefined{}");
            }
            &[]
        }
        Some(_) => {
            return Err(type_error(
                "toolCallsOf is not a function or its return value is not iterable",
            ));
        }
    };
    for call in calls {
        if nullish(call) {
            return Err(cannot_read(call, "name"));
        }
        let mut text = interpolated(property(call, "name"))?.to_string_lossy();
        let input = property(call, "input");
        if nullish(input) {
            text.push_str("{}");
        } else if let Some(input) = stringified(input)? {
            text.push_str(&input);
        }
        buckets.add_text(&text);
    }
    Ok(())
}

/// Estimate tokens for a message array, with the shared estimator.
pub fn estimate_tokens(messages: &[Message], system_prompt_chars: f64) -> Result<f64, JsError> {
    if messages.is_empty() && system_prompt_chars == 0.0 {
        return Ok(0.0);
    }
    let mut buckets = TokenBuckets::default();
    // The system prompt is English: its character count is its latin share.
    buckets.add_latin_chars(system_prompt_chars);
    for message in messages {
        message_into_buckets(message, &mut buckets)?;
    }
    Ok(buckets.total_tokens())
}

fn has_tool_use(message: &Message) -> Result<bool, JsError> {
    if raw_calls(message).is_some_and(has_length) {
        return Ok(true);
    }
    if matches!(content(message), Value::String(_)) {
        return Ok(false);
    }
    Ok(blocks(message, "some")?
        .iter()
        .any(|b| is(b, "type", "tool_use")))
}

/// A user turn that answers tool calls. It may carry gate or reflection text after the results.
fn is_tool_result_message(message: &Message) -> Result<bool, JsError> {
    if !role_is(message, "user") || matches!(content(message), Value::String(_)) {
        return Ok(false);
    }
    Ok(blocks(message, "some")?
        .iter()
        .any(|b| is(b, "type", "tool_result")))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageGroupKind {
    System,
    User,
    AssistantText,
    ToolCall,
}

#[derive(Clone, Debug)]
pub struct MessageGroup {
    pub kind: MessageGroupKind,
    pub messages: Vec<Message>,
}

/// Groups a flat message array into atomic units; a `tool_call` group is an assistant turn and
/// the tool results that follow it.
pub fn group_messages(messages: &[Message]) -> Result<Vec<MessageGroup>, JsError> {
    let mut groups = Vec::new();
    let mut rest = messages.iter().peekable();
    while let Some(message) = rest.next() {
        let mut batch = vec![message.clone()];
        let kind = if role_is(message, "system") {
            MessageGroupKind::System
        } else if role_is(message, "user") {
            MessageGroupKind::User
        } else if role_is(message, "assistant") && has_tool_use(message)? {
            while let Some(next) = rest.peek() {
                if !is_tool_result_message(next)? {
                    break;
                }
                batch.extend(rest.next().cloned());
            }
            MessageGroupKind::ToolCall
        } else {
            MessageGroupKind::AssistantText
        };
        groups.push(MessageGroup {
            kind,
            messages: batch,
        });
    }
    Ok(groups)
}

pub(super) fn flatten(groups: &[MessageGroup]) -> Vec<Message> {
    groups.iter().flat_map(|g| g.messages.clone()).collect()
}

/// `text.length` of a string value, and `text.slice(0, end)`.
pub(super) fn string_of(value: &Value) -> Result<&JsString, JsError> {
    value.as_str().ok_or_else(|| {
        if nullish(value) {
            cannot_read(value, "length")
        } else {
            type_error("text.slice is not a function")
        }
    })
}
