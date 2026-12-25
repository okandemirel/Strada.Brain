//! The JavaScript string calls the readers make, on UTF-16 text.

use sb_js::JsString;

pub(super) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

pub(super) fn js(text: &[u16]) -> JsString {
    JsString::from_units(text.to_vec())
}

pub(super) fn lossy(text: &[u16]) -> String {
    String::from_utf16_lossy(text)
}

pub(super) fn is_space(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(sb_js::is_js_space)
}

pub(super) fn trim_start(text: &[u16]) -> &[u16] {
    let lead = text.iter().take_while(|u| is_space(**u)).count();
    text.get(lead..).unwrap_or_default()
}

pub(super) fn trim_end(text: &[u16]) -> &[u16] {
    let tail = text.iter().rev().take_while(|u| is_space(**u)).count();
    text.get(..text.len() - tail).unwrap_or_default()
}

pub(super) fn trim(text: &[u16]) -> &[u16] {
    sb_js::trim_units(text)
}

/// `text.replace(/\s+/g, " ")`.
pub(super) fn collapse_space(text: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(text.len());
    let mut in_space = false;
    for &unit in text {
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
    out
}

/// `text.split(/\s+/)`: a leading or trailing run leaves an empty part, and `""` is one part.
pub(super) fn split_space(text: &[u16]) -> Vec<&[u16]> {
    let mut parts = Vec::new();
    let mut begin = 0;
    let mut i = 0;
    while i < text.len() {
        if is_space(text[i]) {
            parts.push(&text[begin..i]);
            while i < text.len() && is_space(text[i]) {
                i += 1;
            }
            begin = i;
        } else {
            i += 1;
        }
    }
    parts.push(&text[begin..]);
    parts
}

/// `haystack.indexOf(needle)`, for a needle that is not empty.
pub(super) fn index_of(haystack: &[u16], needle: &[u16]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// `text.slice(from, to)` with both ends inside or clamped to the text.
pub(super) fn slice(text: &[u16], from: usize, to: usize) -> &[u16] {
    let to = to.min(text.len());
    let from = from.min(to);
    &text[from..to]
}
