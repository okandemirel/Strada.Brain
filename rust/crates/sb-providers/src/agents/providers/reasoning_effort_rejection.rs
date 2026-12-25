//! `agents/providers/reasoning-effort-rejection.ts`: recovering from an endpoint that refuses the
//! `reasoning_effort` asked for.

use sb_contracts::agents::providers::provider_core_interface::ReasoningEffort;
use sb_js::{JsError, to_lower_case};

use crate::re::{fixed, test, units};

fixed!(BAD_REQUEST, r"\b400\b|bad request", "iu");
fixed!(NAMES_PARAMETER, r"reasoning[_ ]?effort", "iu");
fixed!(
    THINKING_FORCED,
    r"thinking[^.]*cannot be (?:disabled|turned off)",
    "iu"
);
fixed!(
    ACCEPTED_LIST,
    r"(?:please\s+use|must\s+be(?:\s+one\s+of)?|supported\s+values?\s*(?:are|:))\s*([^.;\n]+)",
    "iu"
);

/// Does this error say the endpoint rejected our `reasoning_effort`?
pub fn is_reasoning_effort_rejection(message: &str) -> Result<bool, JsError> {
    Ok(test(&BAD_REQUEST, message)?
        && (test(&NAMES_PARAMETER, message)? || test(&THINKING_FORCED, message)?))
}

/// Cheapest first.
const EFFORT_PREFERENCE: [ReasoningEffort; 4] = [
    ReasoningEffort::Minimal,
    ReasoningEffort::Low,
    ReasoningEffort::Medium,
    ReasoningEffort::High,
];

/// The effort to retry with, or `None` to send no `reasoning_effort` at all.
pub fn recover_reasoning_effort(
    message: &str,
    rejected: ReasoningEffort,
) -> Result<Option<ReasoningEffort>, JsError> {
    Ok(accepted_efforts(message)?
        .into_iter()
        .find(|effort| *effort != rejected))
}

/// The values an endpoint named as acceptable, cheapest first.
fn accepted_efforts(message: &str) -> Result<Vec<ReasoningEffort>, JsError> {
    let text = units(message);
    let Some(found) = ACCEPTED_LIST.clone().try_exec(&text)? else {
        return Ok(Vec::new());
    };
    // The list is prose ("low, high, or max"), sometimes quoted: take the words.
    let listed = to_lower_case(&String::from_utf16_lossy(
        found.group(&text, 1).unwrap_or_default(),
    ));
    let words: Vec<&str> = listed.split(|c: char| !c.is_ascii_lowercase()).collect();
    Ok(EFFORT_PREFERENCE
        .into_iter()
        .filter(|effort| words.contains(&effort.as_str()))
        .collect())
}
