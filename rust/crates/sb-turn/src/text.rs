//! Small text steps over JavaScript strings.

use sb_js::JsString;

/// `text.trim()`.
pub(crate) fn trim(text: &JsString) -> JsString {
    JsString::from_units(sb_js::trim_units(text.units()).to_vec())
}

/// `parts.join(separator)`.
pub(crate) fn join(parts: &[JsString], separator: &str) -> JsString {
    let separator: Vec<u16> = separator.encode_utf16().collect();
    let units: Vec<&[u16]> = parts.iter().map(JsString::units).collect();
    JsString::from_units(units.join(&separator[..]))
}

/// `parts.filter(Boolean).join(separator)`.
pub(crate) fn join_filled(parts: &[JsString], separator: &str) -> JsString {
    let filled: Vec<JsString> = parts.iter().filter(|p| !p.is_empty()).cloned().collect();
    join(&filled, separator)
}

/// The pieces one after another, as a template literal writes them.
pub(crate) fn concat(parts: &[&[u16]]) -> JsString {
    JsString::from_units(parts.concat())
}

/// A string's UTF-16 units.
pub(crate) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// A template literal over pieces of text: `&str`, `String` and [`JsString`].
macro_rules! js {
    ($($part:expr),+ $(,)?) => {
        $crate::text::concat(&[$( &$crate::text::Piece::piece(&$part)[..] ),+])
    };
}
pub(crate) use js;

pub(crate) trait Piece {
    fn piece(&self) -> Vec<u16>;
}

impl Piece for JsString {
    fn piece(&self) -> Vec<u16> {
        self.units().to_vec()
    }
}

impl Piece for str {
    fn piece(&self) -> Vec<u16> {
        units(self)
    }
}

impl<T: Piece + ?Sized> Piece for &T {
    fn piece(&self) -> Vec<u16> {
        (**self).piece()
    }
}

impl Piece for String {
    fn piece(&self) -> Vec<u16> {
        units(self)
    }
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
