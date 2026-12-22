//! `util.inspect` of a string, as Node's argument errors quote what they were given.

use crate::len16;

/// A longer string is quoted a line at a time (`breakLength` 80, less 4).
const ONE_PIECE: usize = 76;

/// `util.inspect(s)`.
pub fn inspect_str(s: &str) -> String {
    if len16(s) <= ONE_PIECE {
        return quoted(s);
    }
    let lines: Vec<String> = s.split_inclusive('\n').map(quoted).collect();
    lines.join(" +\n  ")
}

/// One piece in the first quote it does not hold, with the control characters written out.
fn quoted(s: &str) -> String {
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
    for c in s.chars() {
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
