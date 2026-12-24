//! `stripInternalDecisionMarkers` of `agents/orchestrator-supervisor-routing.ts`.

use sb_js::{JsString, trim_units};

use super::orchestrator_text_utils::strip_visible_provider_artifacts;
use crate::js_regex::{js, replace};

js_regex!(
    INTERNAL_DECISION_LINE_RE,
    r"^\s*\*{0,2}(DONE_WITH_SUGGESTIONS|DONE|REPLAN|CONTINUE)\*{0,2}\s*$",
    "gim"
);

pub fn strip_internal_decision_markers(text: Option<&JsString>) -> JsString {
    let Some(text) = text else {
        return JsString::new();
    };
    let stripped = replace(&INTERNAL_DECISION_LINE_RE, text.units(), "");
    strip_visible_provider_artifacts(&js(trim_units(&stripped).to_vec()))
}
