//! `agents/not-delivered-report.ts`: approved by every verifier, and still not delivered.

use sb_js::JsString;

use super::autonomy::strada_conformance::{Error, StradaConformanceGuard};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotDeliveredReport {
    pub text: JsString,
    pub reason: String,
}

/// `None` when there is nothing outstanding.
pub fn not_delivered_report(
    conformance: &StradaConformanceGuard,
    final_text: &JsString,
) -> Result<Option<NotDeliveredReport>, Error> {
    let unmet = conformance.unmet_delivery_conditions()?;
    if unmet.is_empty() {
        return Ok(None);
    }
    let reason = unmet.join("; ");
    let mut text = final_text.clone();
    text.push_str(&format!(
        "\n\nNOT DELIVERED — {reason}. This is the run's own measurement, not a review: the work \
         above is real, but it does not yet add up to the thing that was asked for."
    ));
    let text = JsString::from_units(sb_js::trim_units(text.units()).to_vec());
    Ok(Some(NotDeliveredReport { text, reason }))
}
