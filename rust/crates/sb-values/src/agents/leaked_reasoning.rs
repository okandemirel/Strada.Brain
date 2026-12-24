//! `agents/leaked-reasoning.ts`: thinking blocks a provider leaked into the visible reply.

use sb_js::{JsString, trim_units};

use crate::js_regex::{js, replace, test};

js_regex!(
    TERMINATED_REASONING_RE,
    r"<(reasoning|think)>[\s\S]*?<\/\1>",
    "giu"
);
js_regex!(UNTERMINATED_REASONING_RE, r"^\s*<(reasoning|think)>", "iu");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeakedReasoning {
    /// The reply with every closed thinking block removed, trimmed.
    pub text: JsString,
    /// What remains is an unclosed block: the reply holds no answer at all.
    pub reasoning_only: bool,
}

pub fn strip_leaked_reasoning(reply: Option<&JsString>) -> LeakedReasoning {
    let stripped = replace(
        &TERMINATED_REASONING_RE,
        reply.map_or(&[], JsString::units),
        "",
    );
    let text = trim_units(&stripped).to_vec();
    let reasoning_only = test(&UNTERMINATED_REASONING_RE, &text);
    LeakedReasoning {
        text: js(text),
        reasoning_only,
    }
}
