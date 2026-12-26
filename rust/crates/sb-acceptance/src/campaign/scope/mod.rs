//! `scope-report.ts`, split: `rows`, `report`, `waiver`, `rejudge`.

use sb_js::JsString;

/// Text put together from JavaScript strings and literals.
macro_rules! cat {
    ($($part:expr),+ $(,)?) => {{
        let mut out = sb_js::JsString::new();
        $($crate::campaign::scope::Piece::put(&$part, &mut out);)+
        out
    }};
}
pub(crate) use cat;

pub(crate) trait Piece {
    fn put(&self, out: &mut JsString);
}

impl Piece for str {
    fn put(&self, out: &mut JsString) {
        out.push_str(self);
    }
}

impl Piece for String {
    fn put(&self, out: &mut JsString) {
        out.push_str(self);
    }
}

impl Piece for JsString {
    fn put(&self, out: &mut JsString) {
        out.push(self);
    }
}

impl<T: Piece + ?Sized> Piece for &T {
    fn put(&self, out: &mut JsString) {
        (**self).put(out);
    }
}

/// `clip(text, max)` of the report: `scope-verdict.ts`'s.
pub(crate) fn clip(value: &JsString, max: usize) -> JsString {
    crate::campaign::scope_verdict::clip(value, max)
}

pub(crate) fn join(parts: &[JsString], separator: &str) -> JsString {
    crate::campaign::scope_verdict::join(parts, separator)
}

/// `toLowerCase()` of a whole string.
pub(crate) fn lower(value: &JsString) -> JsString {
    JsString::from_units(crate::campaign::scope_verdict::lower(value.units()))
}

pub(crate) fn trimmed(value: &JsString) -> JsString {
    JsString::from_units(sb_js::trim_units(value.units()).to_vec())
}

/// `toISOString()`, which throws for a time no date has.
pub(crate) fn iso(time: f64) -> Result<String, sb_js::JsError> {
    sb_js::date::to_iso_string(time).ok_or_else(|| sb_js::JsError {
        kind: sb_js::ErrorKind::RangeError,
        message: "Invalid time value".to_owned(),
    })
}

pub(crate) mod rejudge;
pub(crate) mod report;
pub(crate) mod rows;
pub(crate) mod waiver;
