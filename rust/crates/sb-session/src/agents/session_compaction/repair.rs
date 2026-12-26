//! Orphan tool-reference repair: what keeps a compacted conversation sendable.

use std::rc::Rc;

use sb_js::json::Value;
use sb_js::{JsError, trim_units};

use crate::agents::conversation_normalizer::distinct;
use crate::agents::message::{
    Message, cannot_read, content, interpolated, is, member, nullish, property, role_is,
    same_value, spread, truthy, type_error, user,
};

/// `msg.tool_calls` where it is truthy, as a list.
fn calls_of(message: &Message) -> Result<&[Value], JsError> {
    match member(message, "tool_calls") {
        Value::Array(calls) => Ok(calls),
        other if !truthy(other) => Ok(&[]),
        // Its characters have no id; what filters them refuses it.
        Value::String(_) => Ok(&[]),
        _ => Err(type_error("calls is not iterable")),
    }
}

/// Removes orphaned tool references: a user message of nothing but results that answer no kept
/// call is dropped, and an assistant message loses the calls whose results are absent.
pub fn drop_orphan_tool_messages(messages: &[Message]) -> Result<Vec<Message>, JsError> {
    // The result ids that survive.
    let mut results: Vec<&Value> = Vec::new();
    for message in messages {
        if !role_is(message, "user") || matches!(content(message), Value::String(_)) {
            continue;
        }
        let Value::Array(blocks) = content(message) else {
            return Err(type_error("msg.content is not iterable"));
        };
        results.extend(
            blocks
                .iter()
                .filter(|b| is(b, "type", "tool_result"))
                .map(|b| property(b, "tool_use_id")),
        );
    }
    let results = distinct(results);
    // The call ids that survive.
    let mut calls: Vec<&Value> = Vec::new();
    for message in messages.iter().filter(|m| role_is(m, "assistant")) {
        for call in calls_of(message)? {
            if nullish(call) {
                return Err(cannot_read(call, "id"));
            }
            calls.push(property(call, "id"));
        }
    }
    let calls = distinct(calls);
    let held = |set: &[&Value], id: &Value| set.iter().any(|seen| same_value(seen, id));

    let mut repaired = Vec::with_capacity(messages.len());
    for message in messages {
        if role_is(message, "assistant") {
            if matches!(member(message, "tool_calls"), Value::String(s) if !s.is_empty()) {
                return Err(type_error("calls.filter is not a function"));
            }
            let own = calls_of(message)?;
            if own.is_empty() {
                repaired.push(message.clone());
                continue;
            }
            let kept: Vec<Value> = own
                .iter()
                .filter(|c| held(&results, property(c, "id")))
                .cloned()
                .collect();
            if kept.len() == own.len() {
                repaired.push(message.clone());
            } else if !kept.is_empty() {
                // Some results survived: keep only the paired calls.
                repaired.push(Rc::new(spread(message, "tool_calls", Value::Array(kept))));
            } else {
                // No paired result: drop the calls, keep the text.
                let mut rest = (**message).clone();
                rest.remove("tool_calls");
                repaired.push(Rc::new(rest));
            }
            continue;
        }
        if role_is(message, "user")
            && let Value::Array(blocks) = content(message)
        {
            let of_results: Vec<&Value> = blocks
                .iter()
                .filter(|b| is(b, "type", "tool_result"))
                .collect();
            if !of_results.is_empty() && of_results.len() == blocks.len() {
                let kept: Vec<Value> = of_results
                    .iter()
                    .filter(|b| held(&calls, property(b, "tool_use_id")))
                    .map(|&b| b.clone())
                    .collect();
                if kept.is_empty() {
                    continue; // fully orphaned
                }
                if kept.len() < of_results.len() {
                    repaired.push(user(Value::Array(kept)));
                    continue;
                }
            }
        }
        repaired.push(message.clone());
    }
    Ok(repaired)
}

/// An assistant turn whose tool calls were all orphaned keeps only its text, often "". Anthropic
/// rejects a non-final message with empty content.
pub(super) fn drop_empty_assistant_turns(messages: Vec<Message>) -> Result<Vec<Message>, JsError> {
    let mut kept = Vec::with_capacity(messages.len());
    for message in messages {
        let mut stays = !role_is(&message, "assistant") || !calls_of(&message)?.is_empty();
        if !stays {
            let text = content(&message);
            stays = !nullish(text) && !trim_units(interpolated(text)?.units()).is_empty();
        }
        if stays {
            kept.push(message);
        }
    }
    Ok(kept)
}

/// Stands in for the turns a compaction cut away, so the conversation still opens with the user.
pub const COMPACTED_CONVERSATION_NOTE: &str =
    "[Earlier turns were compacted; the summary is in the system prompt.]";

pub(super) fn repair_head(mut messages: Vec<Message>) -> Vec<Message> {
    if messages.first().is_some_and(|m| !role_is(m, "user")) {
        messages.insert(0, user(COMPACTED_CONVERSATION_NOTE));
    }
    messages
}
