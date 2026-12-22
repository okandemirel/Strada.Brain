//! `trim` and the one locale case rule the app uses. `toLowerCase` and `toUpperCase` are Rust's
//! `to_lowercase` and `to_uppercase`.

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

/// The combining marks of class other than 0 and 230 that Turkish text can carry: the ones
/// below the letter.
fn is_below_mark(c: char) -> bool {
    matches!(c, '\u{316}'..='\u{319}' | '\u{31C}'..='\u{333}' | '\u{339}'..='\u{33C}')
}
