//! String calls of the original made on UTF-16 text. Patterns are tried on the lossy form, which
//! keeps every unit's position, so a match found there is cut out of the text itself.

use sb_js::{JsString, is_js_space, trim_units};

fn is_space_unit(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(is_js_space)
}

/// `text.trim()`.
pub(crate) fn trim(text: &JsString) -> JsString {
    JsString::from_units(trim_units(text.units()).to_vec())
}

/// `text.trimEnd()`.
pub(crate) fn trim_end(text: &JsString) -> JsString {
    let units = text.units();
    let end = units
        .iter()
        .rposition(|&u| !is_space_unit(u))
        .map_or(0, |last| last + 1);
    JsString::from_units(units.get(..end).unwrap_or_default().to_vec())
}

/// `text.replace(/\s+/g, " ")`.
pub(crate) fn collapse_spaces(text: &JsString) -> JsString {
    let mut out = Vec::with_capacity(text.len());
    let mut in_space = false;
    for &unit in text.units() {
        let space = is_space_unit(unit);
        if !space {
            out.push(unit);
        } else if !in_space {
            out.push(u16::from(b' '));
        }
        in_space = space;
    }
    JsString::from_units(out)
}

/// `text.split(/\s+/u)` of a trimmed text.
pub(crate) fn words(text: &JsString) -> Vec<JsString> {
    collapse_spaces(text)
        .units()
        .split(|&u| u == u16::from(b' '))
        .map(|word| JsString::from_units(word.to_vec()))
        .collect()
}

/// `text.toLowerCase()`, a lone surrogate kept.
pub(crate) fn lower(text: &JsString) -> JsString {
    let mut out = JsString::new();
    let mut run = String::new();
    for unit in char::decode_utf16(text.units().iter().copied()) {
        match unit {
            Ok(c) => run.push(c),
            Err(lone) => {
                out.push_str(&sb_js::to_lower_case(&run));
                run.clear();
                out.push(&JsString::from_units(vec![lone.unpaired_surrogate()]));
            }
        }
    }
    out.push_str(&sb_js::to_lower_case(&run));
    out
}

/// `parts.join(separator)`.
pub(crate) fn join(parts: &[JsString], separator: &str) -> JsString {
    let mut out = JsString::new();
    for (at, part) in parts.iter().enumerate() {
        if at > 0 {
            out.push_str(separator);
        }
        out.push(part);
    }
    out
}

/// `parts.filter(Boolean).join(separator)`.
pub(crate) fn join_filled(parts: &[JsString], separator: &str) -> JsString {
    let filled: Vec<JsString> = parts.iter().filter(|p| !p.is_empty()).cloned().collect();
    join(&filled, separator)
}

/// A template literal over pieces of text.
macro_rules! js {
    ($($part:expr),+ $(,)?) => {{
        let mut out = sb_js::JsString::new();
        $( $crate::agents::autonomy::review_text::Piece::append_to(&$part, &mut out); )+
        out
    }};
}
pub(crate) use js;

pub(crate) trait Piece {
    fn append_to(&self, out: &mut JsString);
}

impl Piece for JsString {
    fn append_to(&self, out: &mut JsString) {
        out.push(self);
    }
}

impl Piece for str {
    fn append_to(&self, out: &mut JsString) {
        out.push_str(self);
    }
}

impl Piece for String {
    fn append_to(&self, out: &mut JsString) {
        out.push_str(self);
    }
}

impl Piece for usize {
    fn append_to(&self, out: &mut JsString) {
        out.push_str(&self.to_string());
    }
}

impl Piece for u32 {
    fn append_to(&self, out: &mut JsString) {
        out.push_str(&self.to_string());
    }
}

impl<T: Piece + ?Sized> Piece for &T {
    fn append_to(&self, out: &mut JsString) {
        (**self).append_to(out);
    }
}
