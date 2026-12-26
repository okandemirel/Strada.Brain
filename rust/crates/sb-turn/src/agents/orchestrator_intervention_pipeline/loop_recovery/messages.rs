//! The checkpoint a blocked loop leaves.

use sb_js::{JsError, JsString, jsre};
use sb_log::sanitize_secrets;
use sb_verify::agents::autonomy::loop_recovery_review::{
    LoopRecoveryBrief, LoopRecoveryReviewDecision,
};

use crate::re::fixed;
use crate::text::{join, join_filled, js, trim, units};

fixed!(SPACES, r"\s+", "g");

/// `text.replace(/\s+/g, " ").trim().slice(0, 80)`.
pub(crate) fn title_of(text: &JsString) -> JsString {
    let mut re = SPACES.clone();
    let collapsed = jsre::replace_all(text.units(), &mut re, &units(" "))
        .map_or_else(|_| text.clone(), JsString::from_units);
    trim(&collapsed).slice(0, Some(80))
}

/// `decision.reason ?? brief.latestReason ?? "Repeated internal review loop detected."`.
pub(crate) fn reason_line(
    brief: &LoopRecoveryBrief,
    decision: &LoopRecoveryReviewDecision,
) -> JsString {
    decision
        .reason
        .clone()
        .or_else(|| brief.latest_reason.clone())
        .unwrap_or_else(|| "Repeated internal review loop detected.".into())
}

pub fn build_loop_recovery_checkpoint_message(
    prompt: &JsString,
    brief: &LoopRecoveryBrief,
    decision: &LoopRecoveryReviewDecision,
    touched_files: &[String],
) -> Result<JsString, JsError> {
    let title = title_of(prompt);
    let title = sanitize_secrets(if title.is_empty() {
        JsString::from("Task checkpoint")
    } else {
        title
    })?;
    let touched: Vec<JsString> = touched_files
        .iter()
        .take(5)
        .map(|file| js!("- ", file))
        .collect();
    let progress: Vec<JsString> = brief
        .recent_user_facing_progress
        .get(brief.recent_user_facing_progress.len().saturating_sub(3)..)
        .unwrap_or_default()
        .iter()
        .map(|line| js!("- ", line))
        .collect();
    let block = |heading: &str, lines: &[JsString]| {
        if lines.is_empty() {
            JsString::default()
        } else {
            js!(heading, join(lines, "\n"))
        }
    };
    Ok(join_filled(
        &[
            js!("Blocked checkpoint: ", title),
            JsString::default(),
            js!("Reason: ", reason_line(brief, decision)),
            brief
                .verifier_summary
                .as_ref()
                .filter(|s| !s.is_empty())
                .map(|s| js!("Verifier: ", s))
                .unwrap_or_default(),
            block("Recent progress:\n", &progress),
            block("Touched files:\n", &touched),
            "Stopped here to avoid growing the same control loop again.".into(),
        ],
        "\n\n",
    ))
}
