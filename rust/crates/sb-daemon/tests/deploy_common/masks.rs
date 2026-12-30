//! Blanks what differs on every run.

// The masking cuts ASCII ids and digits out of its own text.
#![allow(clippy::string_slice, clippy::disallowed_methods)]

/// The ids of the text in the order they appear, as `<id1>`, `<id2>`.
pub fn mask_ids(text: &str) -> String {
    let is_id = |s: &str| {
        s.len() == 36
            && s.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
            })
    };
    let mut seen: Vec<&str> = Vec::new();
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if let Some(found) = rest.get(..36).filter(|s| is_id(s)) {
            let at = seen.iter().position(|s| *s == found).unwrap_or_else(|| {
                seen.push(found);
                seen.len() - 1
            });
            out.push_str(&format!("<id{}>", at + 1));
            rest = &rest[36..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// `"readinessTimestamp":<number>` inside a summary's text.
pub fn mask_summary_time(text: &str) -> String {
    const KEY: &str = "readinessTimestamp\\\":";
    let mut parts = text.split(KEY);
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let digits = part.len() - part.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        out.push_str(KEY);
        if digits > 0 && !part.starts_with('0') {
            out.push_str("\\\"T\\\"");
            out.push_str(&part[digits..]);
        } else {
            out.push_str(part);
        }
    }
    out
}
