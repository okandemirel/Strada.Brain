//! The code and the category of an error.

use sb_contracts::learning::hooks::error_learning_hooks::ErrorAnalysis;
use sb_contracts::learning::types::ErrorCategory;
use sb_js::JsString;

use crate::text::includes;

/// The first C# error code (`CS` and four digits) of an output.
pub(super) fn extract_error_code(output: &JsString) -> Option<String> {
    output.units().windows(6).find_map(|window| {
        let text = String::from_utf16(window).ok()?;
        let digits = text.strip_prefix("CS")?;
        digits
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| text.clone())
    })
}

pub(super) fn infer_error_category(analysis: &ErrorAnalysis) -> Option<ErrorCategory> {
    let summary = &analysis.summary;
    [
        ("missing_type", ErrorCategory::Syntax),
        ("undefined_symbol", ErrorCategory::Logic),
        ("missing_member", ErrorCategory::Logic),
        ("type_mismatch", ErrorCategory::Validation),
        ("syntax", ErrorCategory::Syntax),
        ("missing_reference", ErrorCategory::Resource),
        ("access", ErrorCategory::Permission),
    ]
    .into_iter()
    .find(|(needle, _)| includes(summary, &JsString::from(*needle)))
    .map(|(_, category)| category)
}
