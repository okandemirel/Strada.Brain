//! `core/bootstrap-stages/producer-receipt-text.ts`: the producer's receipt out of its report.

use sb_js::JsString;
use sb_js::Regex;
use sb_js::json::{Value, parse_js};
use sb_js::trim_units;

/// The fenced block a producer stamps for the run it was asked to answer for.
pub const EVIDENCE_FENCE: &str = "strada-evidence";

/// The producer's receipt, verbatim: the body of its fence, trimmed, or the `receipt` field of
/// a report that is one JSON document.
pub fn extract_receipt(content: &JsString) -> Option<JsString> {
    let pattern = format!("```{EVIDENCE_FENCE}\\s*\\n([\\s\\S]*?)\\n```");
    let mut fence = Regex::new(&pattern, "").ok()?;
    let units = content.units();
    let body = fence
        .engine()
        .try_exec(units)
        .ok()
        .flatten()
        .and_then(|found| found.group(units, 1));
    if let Some(body) = body {
        let body = trim_units(body);
        if !body.is_empty() {
            return Some(JsString::from_units(body.to_vec()));
        }
    }
    match &parse_js(content).ok()? {
        Value::Object(report) => {
            let raw = report.get("receipt")?.as_str()?;
            (!trim_units(raw.units()).is_empty()).then(|| raw.clone())
        }
        _ => None,
    }
}
