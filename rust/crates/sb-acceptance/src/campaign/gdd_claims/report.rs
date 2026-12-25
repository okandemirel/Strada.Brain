//! The lines of the delivery report, the refusal sentence, and whether a session must end.

use sb_js::number::number_to_string;
use sb_js::{JsError, JsString, trim_units};

use super::{ClaimAssessment, ClaimKind, ClaimStatus, Comparator, text, units};

fn kind_label(kind: ClaimKind) -> &'static str {
    match kind {
        ClaimKind::Fps => "frame rate",
        ClaimKind::BootSeconds => "boot time",
        ClaimKind::LevelLoadSeconds => "level load time",
        ClaimKind::SessionSeconds => "session length",
        ClaimKind::LevelCount => "level count",
    }
}

fn unit(kind: ClaimKind) -> &'static str {
    match kind {
        ClaimKind::Fps => " fps",
        ClaimKind::LevelCount => "",
        _ => " s",
    }
}

fn sign(comparator: Comparator) -> &'static str {
    match comparator {
        Comparator::Min => "≥",
        Comparator::Max => "≤",
        Comparator::Eq => "=",
    }
}

/// One line per claim for the delivery report.
pub fn describe_claims(
    assessments: &[ClaimAssessment],
    truncated: usize,
    other_level_counts: &[f64],
) -> Vec<JsString> {
    if assessments.is_empty() {
        return vec![
            "GDD numbers: none found (no frame-rate, load-time, level-count or session-length figure in the text)".into(),
        ];
    }
    let mut lines: Vec<JsString> = assessments
        .iter()
        .map(|a| {
            let head = format!(
                "GDD {} {} {}{}",
                kind_label(a.claim.kind),
                sign(a.claim.comparator),
                number_to_string(a.claim.value),
                unit(a.claim.kind)
            );
            match a.status {
                ClaimStatus::Unmeasured => text(&[
                    &units(&format!("{head}: NOT MEASURED — ")),
                    a.note.units(),
                    &units(r#" (GDD: ""#),
                    a.claim.text.units(),
                    &units(r#"")"#),
                ]),
                status => {
                    let word = if status == ClaimStatus::Met {
                        "MET"
                    } else {
                        "NOT MET"
                    };
                    text(&[&units(&format!("{head}: {word} — ")), a.note.units()])
                }
            }
        })
        .collect();
    if !other_level_counts.is_empty() {
        // WHICH RELEASE THIS IS. The largest count wins, and choosing one silently is choosing
        // what to ship.
        let chosen = assessments
            .iter()
            .find(|a| a.claim.kind == ClaimKind::LevelCount)
            .map_or_else(
                || "the largest".to_owned(),
                |a| number_to_string(a.claim.value),
            );
        let others = other_level_counts
            .iter()
            .take(6)
            .map(|&n| number_to_string(n))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(
            format!("GDD level count: measured against {chosen}; the document also names {others} — say which release this delivery is if it is not the largest")
                .into(),
        );
    }
    if truncated > 0 {
        lines.push(format!("GDD numbers: {truncated} further claim(s) not listed").into());
    }
    lines
}

/// The refusal sentence when a claim the medium can answer is not met.
pub fn claims_refusal(assessments: &[ClaimAssessment]) -> Option<JsString> {
    let failed: Vec<Vec<u16>> = assessments
        .iter()
        .filter(|a| a.status == ClaimStatus::NotMet && a.blocking)
        .map(|a| {
            let unit = unit(a.claim.kind);
            let measured = a
                .measured
                .map_or_else(|| "undefined".to_owned(), number_to_string);
            [
                units(&format!(
                    "{} {} {}{unit} measured {measured}{unit} (",
                    kind_label(a.claim.kind),
                    sign(a.claim.comparator),
                    number_to_string(a.claim.value),
                )),
                a.note.units().to_vec(),
                units(")"),
            ]
            .concat()
        })
        .collect();
    if failed.is_empty() {
        return None;
    }
    Some(text(&[
        &units("THE GDD'S OWN NUMBERS ARE NOT MET: "),
        &failed.join(&units("; ")[..]),
        &units(
            ". Fix the game until unity_playthrough measures the budget met; the GDD's number, not a description, is the target.",
        ),
    ]))
}

/// Does this document require a session to END?
pub fn document_requires_an_outcome(
    gdd_text: Option<impl Into<JsString>>,
) -> Result<bool, JsError> {
    let text = gdd_text.map(Into::into).unwrap_or_default();
    let text = text.units();
    if trim_units(text).is_empty() {
        return Ok(false);
    }
    // An explicit endless statement wins.
    if re!(
        r"\b(?:endless|infinite|never\s+ends|sandbox|free\s*play|creative\s+mode|no\s+(?:win|lose|fail)\s+(?:state|condition)|sonsuz|serbest\s+mod)\b",
        "i"
    )
    .test_u(text)?
    {
        return Ok(false);
    }
    re!(
        r"\b(?:win(?:s|ning)?\s+condition|lose\s+condition|loss\s+condition|fail(?:ure)?\s+(?:condition|state)|game\s+over|victory|defeat|you\s+win|you\s+lose|complete\s+the\s+level|clear\s+the\s+(?:level|stage|board)|reach\s+the\s+(?:goal|exit)|kazanma\s+koşulu|kaybetme\s+koşulu|oyun\s+bitti)\b",
        "i"
    )
    .test_u(text)
}
