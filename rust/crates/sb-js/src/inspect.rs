//! `util.inspect` of a string, as Node's argument errors quote what they were given.

use crate::JsString;

/// A longer string is quoted a line at a time (`breakLength` 80, less 4).
const ONE_PIECE: usize = 76;

/// `util.inspect(s)`.
pub fn inspect_str(s: &str) -> String {
    inspect_js(&JsString::from(s))
}

/// [`inspect_str`] of a string that may hold lone surrogates, which are written as escapes.
pub fn inspect_js(s: &JsString) -> String {
    if s.len() <= ONE_PIECE {
        return quoted(s.units());
    }
    let lines: Vec<String> = s
        .units()
        .split_inclusive(|&u| u == u16::from(b'\n'))
        .map(quoted)
        .collect();
    lines.join(" +\n  ")
}

/// One piece in the first quote it does not hold, with the control characters written out.
fn quoted(units: &[u16]) -> String {
    let s = String::from_utf16_lossy(units);
    let quote = if !s.contains('\'') {
        '\''
    } else if !s.contains('"') {
        '"'
    } else if !s.contains('`') && !s.contains("${") {
        '`'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for unit in char::decode_utf16(units.iter().copied()) {
        let c = match unit {
            Ok(c) => c,
            Err(lone) => {
                out.push_str(&format!("\\u{:x}", lone.unpaired_surrogate()));
                continue;
            }
        };
        match c {
            '\'' if quote == '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{C}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\0'..='\u{1f}' | '\u{7f}'..='\u{9f}' => {
                out.push_str(&format!("\\x{:02X}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}
