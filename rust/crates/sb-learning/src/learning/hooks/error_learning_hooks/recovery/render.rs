//! The learned solutions as text for a prompt.

use sb_contracts::learning::types::PatternMatch;
use sb_js::JsString;
use sb_js::number::to_fixed;
use sb_security::security::prompt_injection::sanitize_prompt_injection;

use super::hooks::Result;

pub(super) fn build_recovery_injection(matches: &[PatternMatch]) -> Result<JsString> {
    if matches.is_empty() {
        return Ok(JsString::default());
    }
    let mut text = JsString::from("\n[LEARNED SOLUTIONS]");
    for (i, found) in matches.iter().enumerate() {
        let Some(instinct) = &found.instinct else {
            continue;
        };
        text.push_str(&format!("\n\n{}. ", i + 1));
        text.push(&instinct.name);
        text.push_str(&format!(
            " (confidence: {}%)\n   Match: ",
            to_fixed(found.confidence * 100.0, 0).unwrap_or_default()
        ));
        text.push(&found.match_reason);
        // Stored learning entering a model's context passes the same filter as every other
        // stored text that reaches a prompt.
        text.push_str("\n   Action: ");
        text.push(&sanitize_prompt_injection(
            instinct.action.slice(0, Some(200)),
        )?);
        if instinct.action.len() > 200 {
            text.push_str("...");
        }
    }
    text.push_str("\n\n[END LEARNED SOLUTIONS]");
    Ok(text)
}
