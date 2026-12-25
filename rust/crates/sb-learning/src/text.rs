//! JavaScript string operations on text that may hold a lone surrogate.

use sb_js::JsString;
use sb_js::json::Value;
use sb_js::number::to_number;

/// `text.toLowerCase()`.
pub(crate) fn lower(text: &JsString) -> JsString {
    if let Some(valid) = text.to_utf8() {
        return sb_js::to_lower_case(&valid).into();
    }
    let mut out: Vec<u16> = Vec::with_capacity(text.len());
    let mut part = String::new();
    let flush = |part: &mut String, out: &mut Vec<u16>| {
        out.extend(sb_js::to_lower_case(part).encode_utf16());
        part.clear();
    };
    for unit in char::decode_utf16(text.units().iter().copied()) {
        match unit {
            Ok(c) => part.push(c),
            Err(lone) => {
                flush(&mut part, &mut out);
                out.push(lone.unpaired_surrogate());
            }
        }
    }
    flush(&mut part, &mut out);
    JsString::from_units(out)
}

/// `text.trim()`.
pub(crate) fn trimmed(text: &JsString) -> JsString {
    JsString::from_units(sb_js::trim_units(text.units()).to_vec())
}

/// Whether the unit is one `\s` matches.
pub(crate) fn is_space(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(sb_js::is_js_space)
}

/// `haystack.includes(needle)`.
pub(crate) fn includes(haystack: &JsString, needle: &JsString) -> bool {
    haystack.index_of(needle, 0).is_some()
}

/// `text.replace(/\s+/g, " ")`.
pub(crate) fn collapse_spaces(text: &JsString) -> JsString {
    let mut out: Vec<u16> = Vec::with_capacity(text.len());
    let mut in_space = false;
    for &unit in text.units() {
        if is_space(unit) {
            if !in_space {
                out.push(u16::from(b' '));
            }
            in_space = true;
        } else {
            out.push(unit);
            in_space = false;
        }
    }
    JsString::from_units(out)
}

/// The end of `items.slice(0, end)` over `len` items.
pub(crate) fn slice_end(end: f64, len: usize) -> usize {
    if end.is_nan() {
        return 0;
    }
    let end = end.trunc();
    if end < 0.0 {
        (len as f64 + end).max(0.0) as usize
    } else {
        end.min(len as f64) as usize
    }
}

/// What the original's `<=`, `>` and `+` make of a stored value that should be a number.
pub(crate) fn as_operand(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(n)) => *n,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::String(s)) => to_number(&s.to_string_lossy()),
        None | Some(_) => f64::NAN,
    }
}

/// `text === literal`.
pub(crate) fn is(text: &JsString, literal: &str) -> bool {
    text.units().iter().copied().eq(literal.encode_utf16())
}
