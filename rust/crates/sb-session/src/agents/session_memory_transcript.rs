//! `agents/session-memory-transcript.ts`: the text of a conversation as memory stores it.

use sb_js::json::Value;
use sb_js::{JsError, JsString};

use super::message::{Message, content, interpolated, is, member, property, truthy};

/// `values.join(separator)`: `null` and `undefined` become nothing.
fn join(values: &[&Value], separator: &str) -> Result<JsString, JsError> {
    let mut out = JsString::new();
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            out.push_str(separator);
        }
        if !super::message::nullish(value) {
            out.push(&interpolated(value)?);
        }
    }
    Ok(out)
}

/// One "[role] text" line per message; a message with no text is named, not dropped.
pub fn conversation_transcript(messages: &[Message]) -> Result<JsString, JsError> {
    let mut lines = Vec::with_capacity(messages.len());
    for message in messages {
        let mut line = JsString::from("[");
        line.push(&interpolated(member(message, "role"))?);
        line.push_str("] ");
        match content(message) {
            Value::String(text) => line.push(text),
            Value::Array(blocks) => {
                let texts: Vec<&Value> = blocks
                    .iter()
                    .filter(|b| is(b, "type", "text"))
                    .map(|b| property(b, "text"))
                    .collect();
                if texts.is_empty() {
                    line.push_str("[media message]");
                } else {
                    line.push(&join(&texts, " ")?);
                }
            }
            _ => line.push_str("[complex content]"),
        }
        lines.push(line);
    }
    let mut out = JsString::new();
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            out.push_str("\n");
        }
        out.push(line);
    }
    Ok(out)
}

/// The first 500 characters of a message's text; `None` when there is no message or no text.
pub fn message_text_preview(message: Option<&Message>) -> Result<Option<JsString>, JsError> {
    let Some(message) = message else {
        return Ok(None);
    };
    Ok(match content(message) {
        Value::String(text) => Some(text.slice(0, Some(500))),
        Value::Array(blocks) => {
            let texts: Vec<&Value> = blocks
                .iter()
                .filter(|b| is(b, "type", "text") && truthy(property(b, "text")))
                .map(|b| property(b, "text"))
                .collect();
            Some(join(&texts, " ")?.slice(0, Some(500))).filter(|t| !t.is_empty())
        }
        _ => None,
    })
}
