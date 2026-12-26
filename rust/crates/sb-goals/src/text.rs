//! The string operations of the original that several modules share.

use sb_js::JsString;
use sb_js::jsre::{self, RegExp};

/// `regex.test(text)` of a constant pattern. `false` only if the engine refused it, which the
/// tests of every pattern rule out.
pub(crate) fn test(source: &str, flags: &str, text: &[u16]) -> bool {
    RegExp::from_str(source, flags).is_ok_and(|mut re| re.test(text))
}

/// `text.replace(/source/flags, replacement)`.
pub(crate) fn replace(text: &[u16], source: &str, flags: &str, replacement: &str) -> Vec<u16> {
    let replacement: Vec<u16> = replacement.encode_utf16().collect();
    match RegExp::from_str(source, flags) {
        Ok(mut re) => jsre::replace(text, &mut re, &replacement),
        Err(_) => text.to_vec(),
    }
}

/// `text.trim()`.
pub(crate) fn trimmed(text: &JsString) -> JsString {
    JsString::from_units(sb_js::trim_units(text.units()).to_vec())
}

/// `text.slice(0, max)`.
pub(crate) fn head(text: &JsString, max: usize) -> JsString {
    text.slice(0, Some(i64::try_from(max).unwrap_or(i64::MAX)))
}

/// `value.length > max ? `${value.slice(0, max - 1)}…` : value`.
pub(crate) fn ellipsize(value: &JsString, max: usize) -> JsString {
    if value.len() <= max {
        return value.clone();
    }
    let mut out = head(value, max.saturating_sub(1));
    out.push_str("…");
    out
}

/// `text.split(/\s+/)`.
pub(crate) fn split_spaces(text: &[u16]) -> Vec<JsString> {
    let is_space = |u: u16| char::from_u32(u32::from(u)).is_some_and(sb_js::is_js_space);
    let mut parts = Vec::new();
    let mut current = Vec::new();
    let mut in_space = false;
    for &u in text {
        if is_space(u) {
            if !in_space {
                parts.push(JsString::from_units(std::mem::take(&mut current)));
            }
            in_space = true;
        } else {
            current.push(u);
            in_space = false;
        }
    }
    parts.push(JsString::from_units(current));
    parts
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
        $( $crate::text::Piece::append(&$piece, &mut out); )+
        out
    }};
}
pub(crate) use js;

pub(crate) trait Piece {
    fn append(&self, out: &mut JsString);
}

impl<T: Piece + ?Sized> Piece for &T {
    fn append(&self, out: &mut JsString) {
        (**self).append(out);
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

impl Piece for JsString {
    fn append(&self, out: &mut JsString) {
        out.push(self);
    }
}

/// `${n}`.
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
