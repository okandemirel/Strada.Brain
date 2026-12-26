//! `agents/conversation-normalizer.ts`: the one conversation shape every provider accepts.
//!
//! The content is typed in the original, but restored session files and worker answers are only
//! checked at run time, so everything here reads the values as they come.

use std::rc::Rc;

use sb_js::json::Value;
use sb_js::{JsError, JsString};

use super::message::{
    Message, cannot_read, content, interpolated, is, member, nullish, object, property, role_is,
    same_value, spread, text_block, trimmed_len, truthy, type_error,
};
use super::orchestrator_session_manager_task_turn::{is_system_turn, is_task_turn};

/// The OpenAI adapter's wording, so the model reads one phrasing.
pub const INTERRUPTED_TOOL_RESULT: &str =
    "[no result was recorded for this tool call — it was interrupted before it answered]";
pub const COMPACTED_HEAD_NOTE: &str =
    "[Earlier turns of this conversation are no longer included.]";

fn orphan_as_text(block: &Value) -> Result<Value, JsError> {
    let mut text = JsString::from("[Result of an earlier tool call (");
    text.push(&interpolated(property(block, "tool_use_id"))?);
    text.push_str(") whose request is no longer in this conversation]\n");
    text.push(&interpolated(property(block, "content"))?);
    Ok(text_block(text))
}

/// A `null` or otherwise non-array content is treated as text, never indexed as blocks.
fn blocks_of(content: &Value) -> Vec<Value> {
    match content {
        Value::Array(blocks) => blocks.clone(),
        Value::String(text) if trimmed_len(text) > 0 => vec![text_block(text.clone())],
        _ => Vec::new(),
    }
}

/// `value.length` where the value has one.
fn length(value: &Value) -> Option<f64> {
    match value {
        Value::String(s) => Some(s.len() as f64),
        Value::Array(a) => Some(a.len() as f64),
        Value::Object(o) => o.get("length").and_then(Value::as_number),
        _ => None,
    }
}

fn is_blank_assistant(message: &Message) -> bool {
    let calls = member(message, "tool_calls");
    let called = match calls {
        Value::Object(o) => o.get("length").is_some_and(truthy),
        other => length(other).is_some_and(|n| n != 0.0),
    };
    if !role_is(message, "assistant") || called {
        return false;
    }
    match content(message) {
        Value::String(text) => trimmed_len(text) == 0,
        Value::Array(blocks) => blocks.is_empty(),
        _ => false,
    }
}

/// `calls.map((c) => c.id)`.
fn call_ids(calls: &Value) -> Result<Vec<&Value>, JsError> {
    let Value::Array(calls) = calls else {
        return Err(type_error("calls.map is not a function"));
    };
    calls
        .iter()
        .map(|call| {
            if nullish(call) {
                Err(cannot_read(call, "id"))
            } else {
                Ok(property(call, "id"))
            }
        })
        .collect()
}

/// `new Set(values)`, in the order first seen.
pub(super) fn distinct<'a>(values: impl IntoIterator<Item = &'a Value>) -> Vec<&'a Value> {
    let mut set: Vec<&Value> = Vec::new();
    for value in values {
        if !set.iter().any(|seen| same_value(seen, value)) {
            set.push(value);
        }
    }
    set
}

fn holds(set: &[&Value], value: &Value) -> bool {
    set.iter().any(|seen| same_value(seen, value))
}

/// The next message already answers `calls` exactly, results first: keep it untouched.
fn answers_calls(message: Option<&Message>, calls: &Value) -> Result<bool, JsError> {
    let Some(message) = message else {
        return Ok(false);
    };
    let Value::Array(blocks) = content(message) else {
        return Ok(false);
    };
    if !role_is(message, "user") {
        return Ok(false);
    }
    let ids = distinct(call_ids(calls)?);
    let results: Vec<&Value> = blocks
        .iter()
        .filter(|b| is(b, "type", "tool_result"))
        .collect();
    if results.len() != ids.len() {
        return Ok(false);
    }
    let leading = blocks
        .iter()
        .take(ids.len())
        .all(|b| is(b, "type", "tool_result") && holds(&ids, property(b, "tool_use_id")));
    Ok(leading && distinct(results.iter().map(|b| property(b, "tool_use_id"))).len() == ids.len())
}

/// A user message outside a tool exchange must carry no `tool_result` blocks.
fn without_orphans(message: &Message) -> Result<Message, JsError> {
    let Value::Array(blocks) = content(message) else {
        return Ok(message.clone());
    };
    if !role_is(message, "user") || !blocks.iter().any(|b| is(b, "type", "tool_result")) {
        return Ok(message.clone());
    }
    let blocks = blocks
        .iter()
        .map(|b| {
            if is(b, "type", "tool_result") {
                orphan_as_text(b)
            } else {
                Ok(b.clone())
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Rc::new(spread(message, "content", Value::Array(blocks))))
}

fn answers_one_of(message: &Message, ids: &[&Value]) -> bool {
    blocks_of(content(message))
        .iter()
        .any(|b| is(b, "type", "tool_result") && holds(ids, property(b, "tool_use_id")))
}

struct Answer {
    answer: Message,
    after: Vec<Message>,
    consumed: usize,
}

/// Build the answer to `calls` from the user messages that follow the assistant turn. Every
/// follower up to the last one holding one of these results is folded in (at least the first,
/// when there is one). A task turn or a system turn is never folded.
fn answer_for(calls: &Value, followers: &[Message]) -> Result<Answer, JsError> {
    let ids = distinct(call_ids(calls)?);
    let mut last_with_result = None;
    for (index, follower) in followers.iter().enumerate() {
        if let Value::Array(blocks) = content(follower)
            && blocks
                .iter()
                .any(|b| is(b, "type", "tool_result") && holds(&ids, property(b, "tool_use_id")))
        {
            last_with_result = Some(index);
        }
    }
    let consumed = last_with_result
        .map_or(0, |i| i + 1)
        .max(usize::from(!followers.is_empty()));
    let mut found: Vec<(Value, Value)> = Vec::new();
    let mut rest: Vec<Value> = Vec::new();
    let mut after = Vec::new();
    for follower in followers.iter().take(consumed) {
        // A result of another call in it is an orphan here: `without_orphans` turns it into text.
        if (is_task_turn(follower) || is_system_turn(follower)) && !answers_one_of(follower, &ids) {
            if !blocks_of(content(follower)).is_empty() {
                after.push(follower.clone()); // an empty turn is dropped, as everywhere
            }
            continue;
        }
        for block in blocks_of(content(follower)) {
            if !is(&block, "type", "tool_result") {
                rest.push(block);
                continue;
            }
            let id = property(&block, "tool_use_id");
            if holds(&ids, id) && !found.iter().any(|(seen, _)| same_value(seen, id)) {
                found.push((id.clone(), block.clone()));
            } else {
                rest.push(orphan_as_text(&block)?);
            }
        }
    }
    let mut blocks: Vec<Value> = ids
        .iter()
        .map(|id| {
            found
                .iter()
                .find(|(seen, _)| same_value(seen, id))
                .map_or_else(
                    || {
                        Value::Object(object([
                            ("type", "tool_result".into()),
                            ("tool_use_id", (*id).clone()),
                            ("content", INTERRUPTED_TOOL_RESULT.into()),
                            ("is_error", true.into()),
                        ]))
                    },
                    |(_, block)| block.clone(),
                )
        })
        .collect();
    blocks.append(&mut rest);
    Ok(Answer {
        answer: super::message::user(Value::Array(blocks)),
        after,
        consumed,
    })
}

/// The repaired conversation, or `None` when nothing needed fixing: the original then returns the
/// array it was given. A `TypeError` is what the original throws on tool calls that are no list.
pub fn normalize_conversation(messages: &[Message]) -> Result<Option<Vec<Message>>, JsError> {
    let mut out: Vec<Message> = Vec::new();
    let mut changed = false;
    let mut i = 0;
    while let Some(message) = messages.get(i) {
        if role_is(message, "user") {
            if blocks_of(content(message)).is_empty() {
                // Nothing to send: providers reject an empty turn.
                changed = true;
                i += 1;
                continue;
            }
            let clean = without_orphans(message)?;
            changed |= !Rc::ptr_eq(&clean, message);
            out.push(clean);
            i += 1;
            continue;
        }
        if is_blank_assistant(message) {
            changed = true;
            i += 1;
            continue;
        }
        out.push(message.clone());
        i += 1;
        let calls = member(message, "tool_calls");
        if nullish(calls) || length(calls) == Some(0.0) {
            continue;
        }
        if answers_calls(messages.get(i), calls)? {
            out.extend(messages.get(i).cloned());
            i += 1;
            continue;
        }
        let end = i + messages
            .iter()
            .skip(i)
            .take_while(|m| role_is(m, "user"))
            .count();
        let answer = answer_for(calls, messages.get(i..end).unwrap_or_default())?;
        out.push(answer.answer);
        for message in &answer.after {
            out.push(without_orphans(message)?);
        }
        changed = true;
        i += answer.consumed;
    }
    if out.first().is_some_and(|m| !role_is(m, "user")) {
        // Losing the assistant turn would lose what it did; a note in front keeps the shape legal.
        out.insert(0, super::message::user(COMPACTED_HEAD_NOTE));
        changed = true;
    }
    Ok(changed.then_some(out))
}
