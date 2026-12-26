//! `agents/orchestrator-session-manager-trim.ts`: session history trimming.

use std::rc::Rc;

use sb_js::json::Value;

use crate::SessionError;

use super::message::{Message, content, is, member, role_is, truthy};
use super::orchestrator_session_manager_task_turn::last_task_turn_index;

/// The part of a session that trimming reads and rewrites.
pub struct TrimmableSession<'a> {
    pub messages: &'a mut Vec<Message>,
    pub visible_messages: Option<&'a mut Vec<Message>>,
}

/// A surviving conversation must start on a user turn that is not an orphaned tool result.
fn is_valid_head(message: &Message) -> bool {
    if !role_is(message, "user") {
        return false;
    }
    match content(message) {
        Value::Array(blocks) => !blocks.iter().any(|b| is(b, "type", "tool_result")),
        _ => true,
    }
}

/// Removed messages leave the visible transcript too.
fn drop_from_visible(session: &mut TrimmableSession<'_>, removed: Vec<Message>) -> Vec<Message> {
    if !removed.is_empty()
        && let Some(visible) = session.visible_messages.as_deref_mut()
    {
        visible.retain(|message| !removed.iter().any(|gone| Rc::ptr_eq(gone, message)));
    }
    removed
}

/// A user turn the soft trim may cut at: plain text, and not right after an assistant turn with
/// tool calls.
fn is_safe_boundary(messages: &[Message], i: usize) -> bool {
    let Some(message) = messages.get(i) else {
        return false;
    };
    if !role_is(message, "user") || !matches!(content(message), Value::String(_)) {
        return false;
    }
    let previous = i.checked_sub(1).and_then(|i| messages.get(i));
    !previous.is_some_and(|p| {
        let calls = member(p, "tool_calls");
        let called = match calls {
            Value::Array(calls) => !calls.is_empty(),
            Value::String(s) => !s.is_empty(),
            other => other.get("length").is_some_and(truthy),
        };
        role_is(p, "assistant") && called
    })
}

fn first_safe_boundary(messages: &[Message], from: usize, to: usize) -> Option<usize> {
    (from..=to).find(|&i| is_safe_boundary(messages, i))
}

/// Keep `messages[anchor]` as the head and drop everything before it and the whole turns between
/// it and `cut`. In place.
fn keep_anchor_and_cut(
    session: &mut TrimmableSession<'_>,
    anchor: usize,
    cut: usize,
) -> Vec<Message> {
    let between: Vec<Message> = session.messages.drain(anchor + 1..cut).collect();
    let mut removed: Vec<Message> = session.messages.drain(..anchor).collect();
    removed.extend(between);
    drop_from_visible(session, removed)
}

fn trim_messages(session: &mut TrimmableSession<'_>, count: usize) -> Vec<Message> {
    let count = count.min(session.messages.len());
    let mut removed: Vec<Message> = session.messages.drain(..count).collect();
    // Repair the head after any trim: the hard-cap fallbacks cut at an arbitrary index.
    let invalid = session
        .messages
        .iter()
        .take_while(|m| !is_valid_head(m))
        .count();
    removed.extend(session.messages.drain(..invalid));
    drop_from_visible(session, removed)
}

/// Trim session history at safe boundaries, keeping the run's task turn. Returns the removed
/// messages for persistence. The hard-cap warning needs a logger.
pub fn trim_session_messages(
    session: &mut TrimmableSession<'_>,
    max_messages: usize,
) -> Result<Vec<Message>, SessionError> {
    let length = session.messages.len();
    if length <= max_messages {
        return Ok(Vec::new());
    }
    let overflow = length - max_messages;

    // The task turn is always a valid head.
    let task = last_task_turn_index(session.messages);
    if let Some(task) = task.filter(|&task| task >= overflow) {
        let boundary = first_safe_boundary(session.messages, overflow, task);
        return Ok(trim_messages(session, boundary.unwrap_or(task)));
    }

    // A boundary that does not orphan tool call pairs. When the task turn is kept in front, it
    // takes one slot, so the kept tail starts one later.
    let from = overflow + usize::from(task.is_some());
    let trim_to = first_safe_boundary(session.messages, from, length - 1).filter(|&i| i > 0);
    if let Some(trim_to) = trim_to {
        return Ok(match task {
            Some(task) => keep_anchor_and_cut(session, task, trim_to),
            None => trim_messages(session, trim_to),
        });
    }

    // No safe boundary and past the hard cap: force a trim.
    let hard_cap = max_messages * 2;
    if length > hard_cap {
        let meta = [
            ("size".to_owned(), Value::Number(length as f64)),
            ("hardCap".to_owned(), Value::Number(hard_cap as f64)),
        ];
        crate::agents::log::warn("Session exceeds hard cap, force-trimming", meta)?;
        // Keep the task turn, else the first message a history may start on, and drop the
        // oldest whole turns after it, cutting just before an assistant turn.
        let anchor = task.or_else(|| session.messages.iter().position(is_valid_head));
        if let Some(anchor) = anchor {
            let first_kept = (length + 1).saturating_sub(max_messages).max(anchor + 1);
            let cut = (first_kept..length).find(|&cut| {
                session
                    .messages
                    .get(cut)
                    .is_some_and(|m| role_is(m, "assistant"))
            });
            if let Some(cut) = cut {
                return Ok(keep_anchor_and_cut(session, anchor, cut));
            }
        }
        return Ok(trim_messages(session, overflow));
    }

    Ok(Vec::new())
}
