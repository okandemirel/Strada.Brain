//! What the chat is told about an attached design, around the name the file came with.

use sb_js::JsString;

use super::transition::joined;

/// A design taken in that the approval gate has to confirm first.
pub(super) fn asking_first(name: &JsString, kept: &str) -> JsString {
    joined(&[
        "GDD received (".into(),
        name.clone(),
        format!("){kept} — but the message did not plainly ask to build it, so I am asking first.")
            .into(),
    ])
}

/// A design taken in that is planned at once.
pub(super) fn planning(name: &JsString) -> JsString {
    joined(&[
        "GDD received (".into(),
        name.clone(),
        ") — planning the milestone ladder, then the build starts.".into(),
    ])
}

/// A document no text could be read from.
pub(super) fn unread(name: JsString, reason: &dyn std::fmt::Display) -> JsString {
    joined(&[
        "I received `".into(),
        name,
        format!(
            "`, but {reason}. I am not starting a build from it, \
nor from another design in its place — paste the design into the message, or send it as a TXT file or a PDF with selectable text."
        )
        .into(),
    ])
}
