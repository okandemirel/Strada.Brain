//! The rolling summary: its cap, and how the pipeline's result is split into conversation and
//! summary.

use sb_js::{JsError, JsString, len16};

use crate::agents::message::{Message, content, interpolated, role_is};

use super::repair::{drop_empty_assistant_turns, drop_orphan_tool_messages, repair_head};

/// Hard cap for the rolling summary that accumulates across compactions, about 3000 tokens.
pub const MAX_ROLLING_SUMMARY_CHARS: usize = 12000;

/// Middle-elision marker.
const SUMMARY_TRUNCATION_MARKER: &str = "\n\n[... older summary detail truncated ...]\n\n";

/// Cut an over-long rolling summary in the middle, keeping the head (the original request) and
/// the tail (the newest detail).
pub fn cap_rolling_summary(summary: &JsString) -> JsString {
    if summary.len() <= MAX_ROLLING_SUMMARY_CHARS {
        return summary.clone();
    }
    let budget = MAX_ROLLING_SUMMARY_CHARS - len16(SUMMARY_TRUNCATION_MARKER);
    let head = (budget as f64 * 0.4).floor() as usize;
    let tail = budget - head;
    let mut out = summary.slice(0, Some(head as i64));
    out.push_str(SUMMARY_TRUNCATION_MARKER);
    out.push(&summary.slice((summary.len() - tail) as i64, None));
    out
}

pub(super) fn partition_summary(
    flat: &[Message],
) -> Result<(Vec<Message>, Option<JsString>), JsError> {
    // Orphaned tool references first, then what that can leave behind.
    let conversation: Vec<Message> = flat
        .iter()
        .filter(|m| !role_is(m, "system"))
        .cloned()
        .collect();
    let repaired = repair_head(drop_empty_assistant_turns(drop_orphan_tool_messages(
        &conversation,
    )?)?);
    let mut merged: Option<JsString> = None;
    for held in flat.iter().filter(|m| role_is(m, "system")) {
        let text = interpolated(content(held))?;
        match &mut merged {
            Some(merged) => {
                merged.push_str("\n\n");
                merged.push(&text);
            }
            None => merged = Some(text),
        }
    }
    Ok((repaired, merged.map(|m| cap_rolling_summary(&m))))
}
