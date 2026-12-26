//! Stage 2: replace the oldest groups with an extractive summary.

use sb_js::json::Value;
use sb_js::{JsError, JsString};

use crate::agents::message::{
    Message, cannot_read, content, interpolated, is, member, message, nullish, property, role_is,
    trimmed_len,
};
use crate::agents::orchestrator_session_manager_task_turn::{is_system_turn, is_task_turn};

use super::super::model::{MessageGroup, MessageGroupKind, blocks};

/// Max chars for the extractive summary (about 800 tokens).
const SUMMARY_MAX_CHARS: usize = 3200;

/// A user turn a person (or the task) wrote: not a tool result whose call is gone, not a gate.
fn is_real_user_turn(message: &Message) -> Result<bool, JsError> {
    if !role_is(message, "user") || is_system_turn(message) {
        return Ok(false);
    }
    if let Value::String(text) = content(message) {
        return Ok(trimmed_len(text) > 0);
    }
    Ok(blocks(message, "some")?
        .iter()
        .any(|b| !is(b, "type", "tool_result")))
}

fn user_turn(group: &MessageGroup) -> Option<&Message> {
    group
        .messages
        .first()
        .filter(|_| group.kind == MessageGroupKind::User)
}

/// Index of the user group the later stages keep verbatim: the run's task, the newest task turn.
/// A history without one keeps the newest user turn someone wrote.
pub(in super::super) fn newest_user_group(
    groups: &[MessageGroup],
) -> Result<Option<usize>, JsError> {
    if let Some(task) = groups
        .iter()
        .rposition(|g| user_turn(g).is_some_and(|m| is_task_turn(m)))
    {
        return Ok(Some(task));
    }
    for (index, group) in groups.iter().enumerate().rev() {
        if let Some(first) = user_turn(group)
            && is_real_user_turn(first)?
        {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

fn extract_text(message: &Message) -> Result<JsString, JsError> {
    if let Value::String(text) = content(message) {
        return Ok(text.clone());
    }
    let mut out = JsString::new();
    for (index, block) in blocks(message, "map")?.iter().enumerate() {
        if nullish(block) {
            return Err(cannot_read(block, "type"));
        }
        if index > 0 {
            out.push_str(" ");
        }
        if is(block, "type", "text") {
            let text = property(block, "text");
            if !nullish(text) {
                out.push(&interpolated(text)?);
            }
        } else if is(block, "type", "tool_use") {
            out.push_str("[tool: ");
            out.push(&interpolated(property(block, "name"))?);
            out.push_str("]");
        } else {
            out.push_str("[tool_result]");
        }
    }
    Ok(out)
}

fn cut_with_dots(text: &JsString, chars: usize) -> JsString {
    if text.len() <= chars {
        return text.clone();
    }
    let mut out = text.slice(0, Some(chars as i64));
    out.push_str("...");
    out
}

pub(in super::super) fn summarization(
    groups: Vec<MessageGroup>,
    preserve_recent: usize,
) -> Result<Vec<MessageGroup>, JsError> {
    let (mut sys, mut rest): (Vec<_>, Vec<_>) = groups
        .iter()
        .cloned()
        .partition(|g| g.kind == MessageGroupKind::System);
    if rest.len() <= preserve_recent {
        return Ok(groups);
    }

    // The newest user turn is what the run is answering: it stays verbatim.
    let cut = rest.len() - preserve_recent;
    let last_user = newest_user_group(&rest)?;
    let mut kept = rest.split_off(cut);
    if let Some(last_user) = last_user.filter(|&i| i < rest.len()) {
        kept.insert(0, rest.remove(last_user));
    }
    let to_summarize = rest;

    let mut lines: Vec<JsString> = Vec::new();
    let mut first_user = JsString::new();
    let mut removed = 0;
    for group in &to_summarize {
        removed += group.messages.len();
        for message in &group.messages {
            let text = extract_text(message)?;
            if first_user.is_empty() && role_is(message, "user") {
                first_user = text;
                continue;
            }
            let mut line = JsString::from("- ");
            line.push(&interpolated(member(message, "role"))?);
            line.push_str(": ");
            line.push(&cut_with_dots(&text, 100));
            lines.push(line);
        }
    }

    let mut summary = JsString::from(format!(
        "[Compacted conversation summary \u{2014} {removed} messages removed]\n"
    ));
    if !first_user.is_empty() {
        summary.push_str("\nOriginal user request:\n");
        summary.push(&cut_with_dots(&first_user, 800));
        summary.push_str("\n");
    }
    if let Some(budget) = SUMMARY_MAX_CHARS.checked_sub(summary.len())
        && budget > 0
        && !lines.is_empty()
    {
        let mut used = 0;
        let mut picked = 0;
        for line in &lines {
            if used + line.len() + 1 > budget {
                break;
            }
            picked += 1;
            used += line.len() + 1;
        }
        if picked > 0 {
            summary.push_str("\nConversation flow:\n");
            for (index, line) in lines.iter().take(picked).enumerate() {
                if index > 0 {
                    summary.push_str("\n");
                }
                summary.push(line);
            }
        }
    }

    sys.push(MessageGroup {
        kind: MessageGroupKind::System,
        messages: vec![message("system", Value::String(summary))],
    });
    sys.append(&mut kept);
    Ok(sys)
}
