//! The visual acceptance verdict.

use sb_js::JsString;
use sb_js::number::number_to_string;

use super::frame_select::FrameSelection;
use super::judge::{VisualCheckStatus, VisualConformance};
use crate::campaign::model::text_enum;

text_enum!(VisualAcceptanceStatus {
    Accepted => "accepted",
    Refused => "refused",
    NotMeasured => "not-measured",
});

text_enum!(
    /// Why nothing was measured.
    VisualNotMeasuredReason {
        NoLookDescription => "no-look-description",
        NoFrame => "no-frame",
        NoVisionProvider => "no-vision-provider",
        FrameUnreadable => "frame-unreadable",
        FrameTooLarge => "frame-too-large",
        ProviderFailed => "provider-failed",
        NoAnswer => "no-answer",
        NoVerdictLine => "no-verdict-line",
        CheckThrew => "check-threw",
        NeverRan => "never-ran",
    }
);

#[derive(Clone, Debug, PartialEq)]
pub struct VisualAcceptance {
    pub status: VisualAcceptanceStatus,
    /// The model's sentence, or the reason nothing could be judged.
    pub detail: JsString,
    pub reason: Option<VisualNotMeasuredReason>,
    pub frame_path: Option<String>,
    pub provider: Option<String>,
    /// A refusal that still stood when delivery went ahead.
    pub unresolved: Option<bool>,
    /// Mismatch bounces spent on this milestone.
    pub bounces: Option<f64>,
    /// The frame walk hit its budget.
    pub frame_scan_truncated: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AcceptanceOptions {
    /// Only the gate knows whether it still had a bounce to spend on a mismatch.
    pub unresolved: bool,
    pub bounces: Option<f64>,
}

/// The verdict for a completed look check.
pub fn visual_acceptance(
    result: &VisualConformance,
    frame: &FrameSelection,
    opts: AcceptanceOptions,
) -> VisualAcceptance {
    let verdict = |status, reason, detail: JsString, unresolved| VisualAcceptance {
        status,
        detail,
        reason,
        frame_path: result.frame_path.clone().filter(|p| !p.is_empty()),
        provider: result.provider.clone().filter(|p| !p.is_empty()),
        unresolved,
        bounces: opts.bounces.filter(|b| *b != 0.0 && !b.is_nan()),
        frame_scan_truncated: (frame.truncated == Some(true)).then_some(true),
    };
    if result.status == VisualCheckStatus::Checked {
        return match result.matches {
            Some(true) => verdict(
                VisualAcceptanceStatus::Accepted,
                None,
                result.detail.clone(),
                None,
            ),
            // The mismatch is the measurement.
            Some(false) => verdict(
                VisualAcceptanceStatus::Refused,
                None,
                result.detail.clone(),
                opts.unresolved.then_some(true),
            ),
            None => verdict(
                VisualAcceptanceStatus::NotMeasured,
                Some(VisualNotMeasuredReason::NoVerdictLine),
                join(&[
                    "the vision provider answered without a verdict line: \"".into(),
                    result.detail.clone(),
                    "\"".into(),
                ]),
                None,
            ),
        };
    }
    verdict(
        VisualAcceptanceStatus::NotMeasured,
        Some(result.reason.unwrap_or(VisualNotMeasuredReason::NeverRan)),
        result.detail.clone(),
        None,
    )
}

fn join(parts: &[JsString]) -> JsString {
    let mut out = JsString::new();
    for part in parts {
        out.push(part);
    }
    out
}

/// The verdict when the look check never ran at all. The original's `reason` defaults to
/// `never-ran`.
pub fn visual_acceptance_not_run(
    detail: impl Into<JsString>,
    reason: Option<VisualNotMeasuredReason>,
) -> VisualAcceptance {
    VisualAcceptance {
        status: VisualAcceptanceStatus::NotMeasured,
        reason: Some(reason.unwrap_or(VisualNotMeasuredReason::NeverRan)),
        detail: detail.into(),
        frame_path: None,
        provider: None,
        unresolved: None,
        bounces: None,
        frame_scan_truncated: None,
    }
}

/// One sentence, for a status snapshot or a log line. Never silent.
pub fn describe_visual_acceptance(a: Option<&VisualAcceptance>) -> JsString {
    let Some(a) = a else {
        return "visual acceptance NOT MEASURED: the look was never judged against the GDD".into();
    };
    match a.status {
        VisualAcceptanceStatus::Accepted => join(&[
            "visual acceptance: the frame shows the described game — ".into(),
            a.detail.clone(),
        ]),
        VisualAcceptanceStatus::Refused => join(&[
            "visual acceptance REFUSED: ".into(),
            a.detail.clone(),
            if a.unresolved == Some(true) {
                " (delivered with the refusal standing — the visual bounce was spent)".into()
            } else {
                JsString::new()
            },
        ]),
        VisualAcceptanceStatus::NotMeasured => {
            join(&["visual acceptance NOT MEASURED: ".into(), a.detail.clone()])
        }
    }
}

/// The delivery-report block. Always rendered.
pub fn render_visual_acceptance(a: Option<&VisualAcceptance>) -> JsString {
    let mut lines: Vec<JsString> = vec!["**Does it look like the GDD?**".into()];
    let Some(a) = a else {
        lines.push("- ⚠️ VISUAL ACCEPTANCE NOT MEASURED — nothing judged the delivered look against the GDD, so nothing here says it looks right.".into());
        return lined(&lines);
    };
    match a.status {
        VisualAcceptanceStatus::Accepted => lines.push(join(&[
            "- ✅ VISUAL ACCEPTANCE: MATCH — ".into(),
            a.detail.clone(),
        ])),
        VisualAcceptanceStatus::Refused => {
            lines.push(join(&[
                "- ❌ VISUAL ACCEPTANCE: NO MATCH — ".into(),
                a.detail.clone(),
            ]));
            lines.push(if a.unresolved == Some(true) {
                format!(
                    "- The refusal STANDS: the look was bounced {}× and delivery went ahead anyway.",
                    number_to_string(a.bounces.unwrap_or(1.0))
                )
                .into()
            } else {
                "- The sprint was sent back to fix the look.".into()
            });
        }
        VisualAcceptanceStatus::NotMeasured => lines.push(join(&[
            "- ⚠️ VISUAL ACCEPTANCE NOT MEASURED — ".into(),
            a.detail.clone(),
            ". Nothing here says the delivery looks right.".into(),
        ])),
    }
    if a.status != VisualAcceptanceStatus::NotMeasured {
        lines.push(
            format!(
                "- Judged from `{}` by {}.",
                a.frame_path.as_deref().unwrap_or("?"),
                a.provider.as_deref().unwrap_or("a vision provider")
            )
            .into(),
        );
    }
    if a.frame_scan_truncated == Some(true) {
        lines.push(
            "- The frame scan hit its budget, so the frame judged may not be the newest one captured."
                .into(),
        );
    }
    lined(&lines)
}

fn lined(lines: &[JsString]) -> JsString {
    let units: Vec<&[u16]> = lines.iter().map(JsString::units).collect();
    JsString::from_units(units.join(&u16::from(b'\n')))
}

/// The caveat line for the delivery report's "how these greens were reached" list.
pub fn visual_acceptance_caveat(a: Option<&VisualAcceptance>) -> Option<JsString> {
    let Some(a) = a else {
        return Some(
            "the delivered look was NEVER judged against the GDD — no visual acceptance was measured"
                .into(),
        );
    };
    match a.status {
        VisualAcceptanceStatus::Accepted => None,
        VisualAcceptanceStatus::Refused => (a.unresolved == Some(true)).then(|| {
            join(&[
                "a vision model judged the delivered frame against the GDD's look and REFUSED it: "
                    .into(),
                a.detail.clone(),
            ])
        }),
        VisualAcceptanceStatus::NotMeasured => Some(join(&[
            "visual acceptance was NOT measured — ".into(),
            a.detail.clone(),
        ])),
    }
}

/// The two look fields of one persisted milestone.
#[derive(Clone, Copy, Debug, Default)]
pub struct LookRecord<'a> {
    pub visual_verdict: Option<&'a VisualAcceptance>,
    pub visual_conformance: Option<&'a JsString>,
}

/// The look block for a delivery report, from the milestones as persisted.
pub fn delivery_visual_block(milestones: &[LookRecord<'_>]) -> JsString {
    if let Some(verdict) = milestones.iter().rev().find_map(|m| m.visual_verdict) {
        return render_visual_acceptance(Some(verdict));
    }
    let legacy = milestones
        .iter()
        .rev()
        .filter_map(|m| m.visual_conformance)
        .find(|text| !text.is_empty());
    if let Some(legacy) = legacy {
        return join(&[
            legacy.clone(),
            "\n- ⚠️ This disclosure predates the visual-acceptance verdict, so whether the look was ACCEPTED is not recorded.".into(),
        ]);
    }
    render_visual_acceptance(None)
}
