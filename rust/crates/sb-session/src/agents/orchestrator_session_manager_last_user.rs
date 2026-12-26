//! `agents/orchestrator-session-manager-last-user.ts`: what of a user-role turn is the person's
//! own, the one read behind "what did the user last say".

use sb_js::json::Value;
use sb_js::{JsError, JsString};

use super::conversation_normalizer::INTERRUPTED_TOOL_RESULT;
use super::message::{Message, content, is, property, role_is, spread, trimmed_len, type_error};
use super::orchestrator_session_manager_task_turn::is_system_turn;
use super::recall_ledger::without_recalled_memory;

/// A user turn carrying at least one recorded tool result: its text is the system's.
pub fn is_system_tool_result_turn(message: &Message) -> bool {
    let Value::Array(blocks) = content(message) else {
        return false;
    };
    role_is(message, "user")
        && blocks
            .iter()
            .any(|b| is(b, "type", "tool_result") && !is(b, "content", INTERRUPTED_TOOL_RESULT))
}

/// The person's part of a user turn, or `None` when the turn holds nothing of theirs. A turn that
/// is empty of itself is returned as it is.
pub fn persons_content(message: &Message) -> Result<Option<Value>, JsError> {
    if is_system_turn(message) || is_system_tool_result_turn(message) {
        return Ok(None);
    }
    let raw = content(message);
    // `own` is a new array only when a result was taken out of it.
    let own = match raw {
        Value::Array(blocks) if blocks.iter().any(|b| is(b, "type", "tool_result")) => {
            Some(Value::Array(
                blocks
                    .iter()
                    .filter(|b| !is(b, "type", "tool_result"))
                    .cloned()
                    .collect(),
            ))
        }
        _ => None,
    };
    let narrowed = own.is_some();
    let owned = std::rc::Rc::new(spread(
        message,
        "content",
        own.unwrap_or_else(|| raw.clone()),
    ));
    let (kept, stripped) = match without_recalled_memory(std::slice::from_ref(&owned))?.pop() {
        Some(kept) => {
            let stripped = !std::rc::Rc::ptr_eq(&kept, &owned);
            (kept, stripped)
        }
        None => (owned.clone(), false),
    };
    let result = self::content(&kept).clone();
    let emptied = match &result {
        Value::Array(blocks) => blocks.is_empty(),
        Value::String(text) => trimmed_len(text) == 0,
        Value::Null | Value::Undefined => true,
        _ => return Err(type_error("content?.trim is not a function")),
    };
    Ok((!(emptied && (narrowed || stripped))).then_some(result))
}

/// `textParts.join(" ")` of the text blocks, else "".
pub fn text_of_content(content: Option<&Value>) -> Result<JsString, JsError> {
    match content {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(Value::Array(blocks)) => {
            let mut out = JsString::new();
            for (index, block) in blocks.iter().filter(|b| is(b, "type", "text")).enumerate() {
                if index > 0 {
                    out.push_str(" ");
                }
                let text = property(block, "text");
                if !super::message::nullish(text) {
                    out.push(&super::message::interpolated(text)?);
                }
            }
            Ok(out)
        }
        _ => Ok(JsString::new()),
    }
}
