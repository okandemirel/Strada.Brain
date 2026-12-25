//! The hard quota stop: how long a reset is, written and read back.

use sb_js::number::{number_to_string, round, to_number};
use sb_js::{JsError, JsString, Regex};

/// The phrase in every `QuotaExhaustedError` message, for those who only have the string.
pub const QUOTA_EXHAUSTED_PHRASE: &str = "usage quota exhausted";

/// `~3d`, `~5h`, `~12m`, `~45s`; hours up to two days.
pub fn format_reset_duration(ms: f64) -> String {
    if !ms.is_finite() || ms <= 0.0 {
        return "soon".to_owned();
    }
    let sec = round(ms / 1000.0);
    let (size, unit) = if sec >= 172_800.0 {
        (86_400.0, 'd')
    } else if sec >= 3_600.0 {
        (3_600.0, 'h')
    } else if sec >= 60.0 {
        (60.0, 'm')
    } else {
        (1.0, 's')
    };
    format!("~{}{unit}", number_to_string(round(sec / size)))
}

/// Reads back the `(resets in ~1h)` that [`format_reset_duration`] wrote.
pub fn parse_reset_duration_ms(text: &str) -> Option<f64> {
    let mut clause = Regex::new(r"\(resets in ~(\d+)([dhms])\)", "i").ok()?;
    let found = clause.exec(text).ok()??;
    let group = |at: usize| found.groups.get(at).and_then(Option::as_deref);
    let value = to_number(group(1)?);
    if !value.is_finite() || value <= 0.0 {
        return None;
    }
    let seconds = match sb_js::to_lower_case(group(2)?).as_str() {
        "d" => 86_400.0,
        "h" => 3_600.0,
        "m" => 60.0,
        _ => 1.0,
    };
    Some(value * seconds * 1000.0)
}

/// The provider's own words from a quota-shaped body.
pub(super) fn extract_quota_reason(body: &JsString) -> Result<Option<JsString>, JsError> {
    if body.is_empty() {
        return Ok(None);
    }
    let mut shaped = Regex::new(
        "usage limit|quota|insufficient|balance|out of credit|UsageLimitError|limitName",
        "i",
    )?;
    if !shaped.test_js(body)? {
        return Ok(None);
    }
    let trimmed = |units: &[u16]| JsString::from_units(sb_js::trim_units(units).to_vec());
    let mut message = Regex::new(r#""message"\s*:\s*"([^"]{1,160})""#, "i")?;
    if let Some(found) = message.exec_js(body)?
        && let Some(Some(text)) = found.groups.get(1)
    {
        let whole: JsString = text.as_str().into();
        return Ok(Some(trimmed(whole.units())));
    }
    Ok(body
        .units()
        .split(|&u| u == 0x0a || u == 0x0d)
        .map(trimmed)
        .find(|line| !line.is_empty())
        .map(|line| line.slice(0, Some(160))))
}

/// The seconds a body says its limit resets in.
pub(super) fn body_reset_ms(body: &JsString) -> Result<Option<f64>, JsError> {
    let mut reset = Regex::new(r#""resets_in_seconds"\s*:\s*(\d+)"#, "")?;
    Ok(reset
        .exec_js(body)?
        .and_then(|found| found.groups.get(1).cloned().flatten())
        .map(|digits| to_number(&digits) * 1000.0))
}
