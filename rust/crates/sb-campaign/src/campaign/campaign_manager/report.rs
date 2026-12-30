//! The sentence helpers of the chat lines.

use sb_js::JsString;

use crate::units::js;

/// `text.charAt(0).toUpperCase() + text.slice(1)`: a surrogate pair's half stays as it is.
pub(crate) fn capitalised(text: &JsString) -> JsString {
    let units = text.units();
    let Some((&first, tail)) = units.split_first() else {
        return JsString::new();
    };
    let mut out: Vec<u16> = match char::from_u32(u32::from(first)) {
        Some(c) => sb_js::to_upper_case(&c.to_string())
            .encode_utf16()
            .collect(),
        None => vec![first],
    };
    out.extend_from_slice(tail);
    js(out)
}
