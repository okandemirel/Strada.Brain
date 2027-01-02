//! The lines that quote a file's name as it was sent, half a character and all.

use sb_js::JsString;

use super::commands::CONFIRM_GATE_REPLY;
use super::transition::joined;

/// The design is held for a yes: the message did not plainly ask to build it.
pub(super) fn asking_first(name: JsString, kept: &str, also: JsString) -> JsString {
    joined(&[
        "GDD received (".into(),
        name,
        format!("){kept} — but the message did not plainly ask to build it, so I am asking first.")
            .into(),
        also,
        format!(" {CONFIRM_GATE_REPLY}").into(),
    ])
}

pub(super) fn planning(name: JsString) -> JsString {
    joined(&[
        "GDD received (".into(),
        name,
        ") — planning the milestone ladder, then the build starts.".into(),
    ])
}

pub(super) fn not_readable(name: JsString, reason: &str) -> JsString {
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
