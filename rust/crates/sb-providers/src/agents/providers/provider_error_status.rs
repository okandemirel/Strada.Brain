//! `agents/providers/provider-error-status.ts`: what a provider error says about itself.

use sb_js::JsError;
use sb_js::jsre::RegExp;
use sb_js::number::{number_to_string, to_number};

use crate::re::{fixed, test, units};

/// The source of [`MODEL_UNSUPPORTED_RE`], flags `i`.
pub const MODEL_UNSUPPORTED_SOURCE: &str = r"ModelError|model[\s\S]{0,80}not supported|unsupported model|no such model|model[\s\S]{0,40}(not found|does not exist)";

// A gateway reports the configured model id as unknown or unsupported: a config mismatch, not an
// auth failure, so it stays retryable.
fixed!(MODEL_UNSUPPORTED, MODEL_UNSUPPORTED_SOURCE, "i");
fixed!(
    STATED_STATUS,
    r"\bAPI error (\d{3})\b|\bHTTP (\d{3})\b|^(\d{3})\b",
    ""
);

/// `MODEL_UNSUPPORTED_RE.test(message)`.
pub fn model_unsupported(message: &str) -> Result<bool, JsError> {
    test(&MODEL_UNSUPPORTED, message)
}

/// The HTTP status an error reports: `status` when the error has a numeric one, else the leading
/// marker the adapters write ("<name> API error 401: …", "(HTTP 401)", or a message that starts
/// with the status).
pub fn http_status_of(status: Option<f64>, message: &str) -> Result<Option<f64>, JsError> {
    if status.is_some() {
        return Ok(status);
    }
    let text = units(message);
    let found = STATED_STATUS.clone().try_exec(&text)?;
    Ok(found.and_then(|m| {
        let code = (1..=3).find_map(|group| m.group(&text, group))?;
        Some(to_number(&String::from_utf16_lossy(code)))
    }))
}

/// Whether the error reports one of `codes`. The status the error states decides; a bare number
/// in the text counts only when it states none.
pub fn reports_http_status(
    status: Option<f64>,
    message: &str,
    codes: &[f64],
) -> Result<bool, JsError> {
    if let Some(status) = http_status_of(status, message)? {
        // `includes` finds NaN.
        return Ok(codes
            .iter()
            .any(|code| *code == status || (code.is_nan() && status.is_nan())));
    }
    let listed: Vec<String> = codes.iter().map(|code| number_to_string(*code)).collect();
    let re = RegExp::from_str(&format!(r"\b(?:{})\b", listed.join("|")), "")?;
    test(&re, message)
}
