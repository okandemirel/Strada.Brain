//! `agents/turn-context.ts`: what the agent loop rebuilds for every model call, sent at the end
//! of the call's last user turn instead of inside the system prompt.

use std::rc::Rc;

use sb_js::json::Value;
use sb_js::{JsError, JsString};

use super::message::{
    Message, content, interpolated, role_is, spread, text_block, type_error, user,
};

/// The first line of every turn context, so the model does not read it as the user's words.
pub const TURN_CONTEXT_HEADER: &str = "[Turn context from Strada Brain, rebuilt for this call: the current phase, plan, role and run state. It is not a message from the user.]";

fn joined(parts: &[JsString]) -> JsString {
    let mut out = JsString::new();
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            out.push_str("\n\n");
        }
        out.push(part);
    }
    out
}

/// The sections that are not blank, under the header; "" when every section is blank.
pub fn compose_turn_context(sections: &[Option<JsString>]) -> JsString {
    let mut parts = vec![JsString::from(TURN_CONTEXT_HEADER)];
    parts.extend(
        sections
            .iter()
            .flatten()
            .map(|s| JsString::from_units(sb_js::trim_units(s.units()).to_vec()))
            .filter(|s| !s.is_empty()),
    );
    if parts.len() == 1 {
        return JsString::new();
    }
    joined(&parts)
}

/// `content` with `text` after everything it already holds. A content that is neither a string
/// nor a list cannot be spread into one.
fn append_text(content: &Value, text: &JsString) -> Result<Value, JsError> {
    match content {
        Value::String(held) => Ok(Value::String(joined(&[held.clone(), text.clone()]))),
        Value::Array(blocks) => {
            let mut blocks = blocks.clone();
            blocks.push(text_block(text.clone()));
            Ok(Value::Array(blocks))
        }
        other => Err(type_error(format!(
            "{} is not iterable",
            interpolated(other)?
        ))),
    }
}

/// The messages to send: `messages` with the turn context after the last user turn's content. A
/// conversation that does not end on a user turn gets one that holds only the context.
/// `messages` itself is never changed; `None` when there is no context.
pub fn with_turn_context(
    messages: &[Message],
    turn_context: Option<&JsString>,
) -> Result<Option<Vec<Message>>, JsError> {
    let Some(context) = turn_context.filter(|c| !c.is_empty()) else {
        return Ok(None);
    };
    let mut out = messages.to_vec();
    match out.last_mut() {
        Some(last) if role_is(last, "user") => {
            let text = append_text(content(last), context)?;
            *last = Rc::new(spread(last, "content", text));
        }
        _ => out.push(user(context.clone())),
    }
    Ok(Some(out))
}

/// Add `text` to the history for good, at the end of its last user turn. Returns false, and
/// changes nothing, when the history does not end on a user turn.
pub fn append_to_last_user_turn(
    messages: &mut [Message],
    text: &JsString,
) -> Result<bool, JsError> {
    match messages.last_mut() {
        Some(last) if !text.is_empty() && role_is(last, "user") => {
            let appended = append_text(content(last), text)?;
            *last = Rc::new(spread(last, "content", appended));
            Ok(true)
        }
        _ => Ok(false),
    }
}
