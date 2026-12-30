//! The few `String.prototype` calls on UTF-16 units that the modules share.

use sb_js::JsString;

pub(crate) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

pub(crate) fn lossy(text: &[u16]) -> String {
    String::from_utf16_lossy(text)
}

pub(crate) fn js(text: Vec<u16>) -> JsString {
    JsString::from_units(text)
}

/// `text.slice(from, to)` for positions that are not negative.
pub(crate) fn sl(text: &[u16], from: usize, to: usize) -> &[u16] {
    let to = to.min(text.len());
    text.get(from.min(to)..to).unwrap_or_default()
}

/// `text.slice(from)`.
pub(crate) fn rest(text: &[u16], from: usize) -> &[u16] {
    sl(text, from, text.len())
}

/// `text.toLowerCase()`: a lone surrogate stays as it is.
pub(crate) fn lower(text: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(text.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut Vec<u16>| {
        out.extend(sb_js::to_lower_case(run).encode_utf16());
        run.clear();
    };
    for piece in char::decode_utf16(text.iter().copied()) {
        match piece {
            Ok(c) => run.push(c),
            Err(lone) => {
                flush(&mut run, &mut out);
                out.push(lone.unpaired_surrogate());
            }
        }
    }
    flush(&mut run, &mut out);
    out
}

/// `text.indexOf(needle, from)`, an empty needle included.
pub(crate) fn index_of(text: &[u16], needle: &[u16], from: usize) -> Option<usize> {
    let from = from.min(text.len());
    if needle.is_empty() {
        return Some(from);
    }
    text.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|at| at + from)
}

pub(crate) fn includes(text: &[u16], needle: &str) -> bool {
    index_of(text, &units(needle), 0).is_some()
}

/// `text.split(needle).join(" ")`.
pub(crate) fn split_join_space(text: &[u16], needle: &[u16]) -> Vec<u16> {
    let space = u16::from(b' ');
    if needle.is_empty() {
        return text.iter().flat_map(|&u| [space, u]).skip(1).collect();
    }
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = index_of(text, needle, from) {
        out.extend_from_slice(sl(text, from, at));
        out.push(space);
        from = at + needle.len();
    }
    out.extend_from_slice(rest(text, from));
    out
}
