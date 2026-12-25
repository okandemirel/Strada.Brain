//! The visual acceptance verdict.

use sb_js::JsString;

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
