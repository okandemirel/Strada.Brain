//! `tasks/interruption.ts`: when the system stopped a task, said in a way prose cannot imitate.

use sb_js::JsString;

pub const SYSTEM_INTERRUPTION_MARKER: &str = "[strada:interrupted=system]";

/// The abort reason the executor uses when the process itself is going away.
pub const SHUTDOWN_ABORT_REASON: &str = "shutting down";

/// What `/retry` writes on the blocked task it reruns.
pub const SUPERSEDED_BY_RETRY: &str = "superseded by /retry resubmission";

/// Did the system stop this task, not the task reporting the word?
pub fn system_interrupted(text: Option<&JsString>) -> bool {
    let units = text.map_or(&[][..], JsString::units);
    let is_space = |u: &&u16| char::from_u32(u32::from(**u)).is_some_and(sb_js::is_js_space);
    let start = units.iter().take_while(is_space).count();
    let marker: Vec<u16> = SYSTEM_INTERRUPTION_MARKER.encode_utf16().collect();
    units
        .get(start..)
        .is_some_and(|rest| rest.starts_with(&marker))
}

/// The marker, once, in front of a message a person reads.
pub fn mark_system_interruption(message: &JsString) -> JsString {
    if system_interrupted(Some(message)) {
        return message.clone();
    }
    let mut marked = JsString::from(SYSTEM_INTERRUPTION_MARKER);
    marked.push_str(" ");
    marked.push(message);
    marked
}
