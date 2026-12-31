//! The regular expressions the wiring reads a tool's answer with.

use sb_js::JsString;
use sb_js::Regex;

/// `/pattern/i.test(text)`.
pub(crate) fn says(pattern: &str, text: &JsString) -> bool {
    Regex::new(pattern, "i").is_ok_and(|mut re| re.test_js(text).unwrap_or(false))
}

/// `new RegExp(pattern, flags).exec(text)?.[1]`.
pub(crate) fn group(pattern: &str, flags: &str, text: &JsString) -> Option<JsString> {
    let mut re = Regex::new(pattern, flags).ok()?;
    let units = text.units();
    let found = re.engine().try_exec(units).ok().flatten()?;
    found
        .group(units, 1)
        .map(|g| JsString::from_units(g.to_vec()))
}

/// `Number(digits)` of a run of digits.
pub(crate) fn digits(text: &JsString) -> f64 {
    text.to_string_lossy().parse().unwrap_or(f64::NAN)
}
