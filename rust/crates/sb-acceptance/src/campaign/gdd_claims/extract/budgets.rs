//! What the play-through runner may spend: actions per session, and how long one may take.

use sb_js::number::to_number;
use sb_js::{JsError, JsString, trim_units};

use super::super::clause::to_seconds;
use super::super::{ClaimKind, units};
use super::numeric::extract_numeric_claims;
use crate::re::Pattern;

/// The actions one session may take, when the document states them: the largest stated figure.
pub fn extract_action_budget(gdd_text: impl Into<JsString>) -> Result<Option<f64>, JsError> {
    let budget = re!(
        r"\b(\d{1,4})\s+(?:taps|clicks|moves|actions|swipes|inputs|turns|drags|placements)\b[^.\n]{0,24}?\b(?:per|a|each|in\s+a|in\s+each)\s+(?:session|level|round|match|run|game|stage|puzzle)\b",
        "gi"
    );
    let text = gdd_text.into().into_units();
    let mut most = 0.0_f64;
    for m in budget.all_u(&text)? {
        let value = to_number(&String::from_utf16_lossy(
            m.group(&text, 1).unwrap_or_default(),
        ));
        if value.is_finite() && value > 0.0 && value <= 5000.0 {
            most = most.max(value);
        }
    }
    Ok((most > 0.0).then_some(most))
}

/// `DURATION_LABEL_RE`: a label of a duration in a label/value table.
fn duration_label_re() -> Pattern {
    re!(
        r"^(?:median|average|typical|target|max(?:imum)?|expected)?\s*(?:level|session|round|match|run|puzzle|stage)\s*(?:duration|length|time)\b",
        "i"
    )
}

/// `DURATION_LABEL_RE.test(line)`.
pub fn is_duration_label(line: &[u16]) -> Result<bool, JsError> {
    duration_label_re().test_u(line)
}

/// The longest ONE RUN may spend on ONE session, whatever the document says.
pub const MAX_SESSION_ALLOWANCE_SECONDS: f64 = 3600.0;

pub fn extract_session_allowance_seconds(
    gdd_text: impl Into<JsString>,
) -> Result<Option<f64>, JsError> {
    let gdd_text = gdd_text.into();
    let mut longest = 0.0_f64;
    // What the prose already states, ceilings and floors alike.
    for c in extract_numeric_claims(&gdd_text)?.claims {
        if c.kind == ClaimKind::SessionSeconds {
            longest = longest.max(c.value);
        }
    }
    // …and what a label/value table states, on the line the label introduces or the next one.
    let text = gdd_text.units();
    let newline = u16::from(b'\n');
    let mut raw: Vec<&[u16]> = text.split(|&u| u == newline).collect();
    let breaks = raw.len() - 1;
    for line in raw.iter_mut().take(breaks) {
        *line = line.strip_suffix(&[u16::from(b'\r')]).unwrap_or(line);
    }
    let edges = re!(r"^[\s•\t|-]+|[\s|]+$", "g");
    let mut lines = Vec::with_capacity(raw.len());
    for line in raw {
        lines.push(edges.replace_u(line, "")?);
    }
    // A clause that changes the subject, to a DAY, a WEEK or a SITTING, ends the read.
    let other_subject = re!(
        r"\b(?:per\s+(?:day|week|month|dau|user|player)|daily|weekly|sitting|session\s+count|retention)\b",
        "i"
    );
    let duration_value = re!(
        r"(\d+(?:\.\d+)?)\s*(?:[-–~]|to)\s*(\d+(?:\.\d+)?)\s*(ms|s|secs?|seconds?|min(?:ute)?s?)\b|(\d+(?:\.\d+)?)\s*(ms|s|secs?|seconds?|min(?:ute)?s?)\b",
        "gi"
    );
    let semicolon = u16::from(b';');
    for (i, label) in lines.iter().enumerate() {
        if !is_duration_label(label)? {
            continue;
        }
        // A LABEL AND ITS VALUE MAY BE SEPARATED BY BLANK LINES.
        let mut nearby: Vec<Vec<u16>> = Vec::new();
        for (j, line) in lines.iter().enumerate().skip(i) {
            if nearby.len() >= 3 {
                break;
            }
            if j > i && trim_units(line).is_empty() {
                continue;
            }
            // Within the clause the label introduces, and every one still about a session.
            let mut kept: Vec<&[u16]> = Vec::new();
            for clause in line.split(|&u| u == semicolon) {
                if !other_subject.test_u(clause)? {
                    kept.push(clause);
                }
            }
            nearby.push(kept.join(&semicolon));
        }
        for candidate in nearby {
            let mut found = false;
            for m in duration_value.all_u(&candidate)? {
                let unit = m
                    .group(&candidate, 3)
                    .or_else(|| m.group(&candidate, 5))
                    .map_or_else(|| units("s"), <[u16]>::to_vec);
                let figure = m
                    .group(&candidate, 2)
                    .or_else(|| m.group(&candidate, 1))
                    .or_else(|| m.group(&candidate, 4))
                    .unwrap_or_default();
                let upper = to_seconds(to_number(&String::from_utf16_lossy(figure)), &unit);
                if upper > 0.0 && upper <= 4.0 * 3600.0 {
                    longest = longest.max(upper);
                    found = true;
                }
            }
            if found {
                break;
            }
        }
    }
    // A SESSION IS NOT A SITTING.
    let bounded = longest.min(MAX_SESSION_ALLOWANCE_SECONDS);
    Ok((bounded > 0.0).then_some(bounded))
}
