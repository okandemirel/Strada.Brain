//! The time-box directives a prompt carries.

use sb_js::{JsError, JsString};

use crate::re::{Rx, js_regex};
use crate::units::js;

js_regex!(
    NARROWING,
    r"\n\nTIME BOX \([^)]*\):[\s\S]*?beats another broad attempt\.",
    "g"
);
js_regex!(EXHAUSTED, r"\n\nTIME BOX EXHAUSTED \([^)]*\):[^\n]*", "g");

/// Remove every time-box directive from a prompt, so the one appended next is the only one the
/// sprint reads.
pub fn strip_time_box_directives(prompt: &JsString) -> Result<JsString, JsError> {
    let narrowed = NARROWING.sub(prompt.units(), "")?;
    Ok(js(EXHAUSTED.sub(&narrowed, "")?))
}
