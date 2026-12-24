//! `stripVisibleProviderArtifacts` of `agents/orchestrator-text-utils.ts`.

use sb_js::{JsString, trim_units};

use crate::js_regex::{js, replace};

js_regex!(
    PROVIDER_REASONING_BLOCK_RE,
    r"(?:<reasoning>|<think>)\s*[\r\n][\s\S]*?[\r\n]\s*(?:<\/reasoning>|<\/think>)\s*(?:[\r\n]+)?",
    "giu"
);

pub fn strip_visible_provider_artifacts(response_text: &JsString) -> JsString {
    let stripped = replace(&PROVIDER_REASONING_BLOCK_RE, response_text.units(), "");
    js(trim_units(&stripped).to_vec())
}
