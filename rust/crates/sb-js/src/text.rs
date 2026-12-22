//! `trim` and the one locale case rule the app uses. `toLowerCase` and `toUpperCase` are Rust's
//! `to_lowercase` and `to_uppercase`.

use icu_normalizer::properties::CanonicalCombiningClassMapBorrowed;

const CLASSES: CanonicalCombiningClassMapBorrowed<'static> =
    CanonicalCombiningClassMapBorrowed::new();

/// The characters `String.prototype.trim` removes: Unicode's spaces and line ends with U+FEFF,
/// without U+0085, which Rust's `trim` removes.
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r'
            | ' '
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

pub fn trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

pub fn trim_start(s: &str) -> &str {
    s.trim_start_matches(is_js_space)
}

pub fn trim_end(s: &str) -> &str {
    s.trim_end_matches(is_js_space)
}

/// `trim` over code units, for text that may hold a lone surrogate.
pub fn trim_units(units: &[u16]) -> &[u16] {
    // Every space is one unit, and a surrogate is none of them.
    let kept = |&u: &u16| !char::from_u32(u32::from(u)).is_some_and(is_js_space);
    let from = units.iter().position(kept).unwrap_or(units.len());
    let to = units.iter().rposition(kept).map_or(from, |last| last + 1);
    units.get(from..to).unwrap_or_default()
}

/// `s.toLocaleLowerCase("tr")`.
pub fn to_locale_lower_case_tr(s: &str) -> String {
    let mut mapped = String::new();
    let mut chars = s.chars().peekable();
    // Inside a combining sequence that began with `I`, a later U+0307 still belongs to it
    // unless a starter or another mark above stands between.
    let mut after_capital_i = false;
    while let Some(c) = chars.next() {
        match c {
            'İ' => mapped.push('i'),
            'I' => {
                after_capital_i = true;
                mapped.push(if dot_above_follows(chars.clone()) {
                    'i'
                } else {
                    'ı'
                });
                continue;
            }
            '\u{307}' if after_capital_i => {}
            c if after_capital_i && is_below_mark(c) => {
                mapped.push(c);
                continue;
            }
            c => mapped.push(c),
        }
        after_capital_i = false;
    }
    mapped.to_lowercase()
}

fn dot_above_follows(mut rest: impl Iterator<Item = char>) -> bool {
    rest.find(|&c| !is_below_mark(c)) == Some('\u{307}')
}

/// A combining mark that does not stand between an `I` and its dot: of a class other than 0 (a
/// starter) and 230 (above).
fn is_below_mark(c: char) -> bool {
    !matches!(CLASSES.get_u8(c), 0 | 230)
}
