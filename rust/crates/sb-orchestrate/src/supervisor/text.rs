//! String operations of the original that several modules share.

use sb_js::JsString;

/// `text.trim()`.
pub(crate) fn trimmed(text: &JsString) -> JsString {
    JsString::from_units(sb_js::trim_units(text.units()).to_vec())
}

/// `text.toLowerCase()`: what is not a surrogate pair stays as it is.
pub(crate) fn lower(text: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(text.len());
    let mut run = String::new();
    for c in char::decode_utf16(text.iter().copied()) {
        match c {
            Ok(c) => run.push(c),
            Err(lone) => {
                out.extend(sb_js::to_lower_case(&run).encode_utf16());
                run.clear();
                out.push(lone.unpaired_surrogate());
            }
        }
    }
    out.extend(sb_js::to_lower_case(&run).encode_utf16());
    out
}

/// `text.slice(0, max)`.
pub(crate) fn head(text: &JsString, max: usize) -> JsString {
    text.slice(0, Some(i64::try_from(max).unwrap_or(i64::MAX)))
}

/// `parts.join(separator)`.
pub(crate) fn join(parts: &[JsString], separator: &str) -> JsString {
    let mut out = JsString::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push_str(separator);
        }
        out.push(part);
    }
    out
}

/// A template literal: the pieces one after another.
macro_rules! js {
    ($($piece:expr),+ $(,)?) => {{
        let mut out = sb_js::JsString::new();
        $( $crate::supervisor::text::Piece::append(&$piece, &mut out); )+
        out
    }};
}
pub(crate) use js;

pub(crate) trait Piece {
    fn append(&self, out: &mut JsString);
}

impl Piece for JsString {
    fn append(&self, out: &mut JsString) {
        out.push(self);
    }
}

impl Piece for str {
    fn append(&self, out: &mut JsString) {
        out.push_str(self);
    }
}

impl Piece for String {
    fn append(&self, out: &mut JsString) {
        out.push_str(self);
    }
}

impl Piece for f64 {
    fn append(&self, out: &mut JsString) {
        out.push_str(&sb_js::number::number_to_string(*self));
    }
}

impl Piece for usize {
    fn append(&self, out: &mut JsString) {
        out.push_str(&self.to_string());
    }
}

impl<T: Piece + ?Sized> Piece for &T {
    fn append(&self, out: &mut JsString) {
        (**self).append(out);
    }
}
