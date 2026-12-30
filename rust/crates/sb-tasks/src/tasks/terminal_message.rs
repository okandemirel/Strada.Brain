//! `tasks/terminal-message.ts`: what a user reads when a run stops.

use sb_js::JsString;
use sb_values::agents::autonomy::terminal_outcome::is_stock_notice;

use crate::js::{test, trimmed};

/// A control-plane tag rather than a sentence: "blocked", "blocked:ask_user".
const MACHINE_TAG_RE: &str = "^[a-z][a-z0-9_-]*(?::[a-z0-9_-]+)*$";

fn is_machine_tag(text: &JsString) -> bool {
    test(MACHINE_TAG_RE, "u", text.units())
}

/// The message to store and show for a terminal outcome: the reason, unless it is a bare tag and
/// the worker said something a person can read.
pub fn terminal_message(
    reason: Option<&JsString>,
    output: Option<&JsString>,
    fallback: &JsString,
) -> JsString {
    let reason = reason.map(trimmed).unwrap_or_default();
    let output = output.map(trimmed).unwrap_or_default();

    if !reason.is_empty() && !is_machine_tag(&reason) {
        return reason;
    }
    if !output.is_empty() {
        return output;
    }
    if reason.is_empty() {
        fallback.clone()
    } else {
        reason
    }
}

/// Why a supervised step stopped: the same words, with a tag that says more than the status kept
/// ahead of them.
pub fn tagged_terminal_message(
    reason: Option<&JsString>,
    output: Option<&JsString>,
    fallback: &JsString,
) -> JsString {
    // The system's stock notice for a stop is not something the worker said.
    let empty = JsString::new();
    let said = if is_stock_notice(output) {
        Some(&empty)
    } else {
        output
    };
    let words = terminal_message(reason, said, fallback);
    let tag = reason.map(trimmed).unwrap_or_default();
    if crate::js::includes(&tag, ":") && is_machine_tag(&tag) && words != tag {
        let mut out = tag;
        out.push_str(" — ");
        out.push(&words);
        out
    } else {
        words
    }
}
