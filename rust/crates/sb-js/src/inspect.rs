//! `util.inspect` of a string, as Node's argument errors quote what they were given, and of a
//! JSON value, as `console.log` prints it.

use icu_normalizer::ComposingNormalizerBorrowed;
use icu_properties::CodePointMapData;
use icu_properties::props::{EastAsianWidth, GeneralCategory, GeneralCategoryGroup};

use crate::json::Value;
use crate::number::number_to_string;
use crate::{JsString, len16};

/// A longer string is quoted a line at a time (`breakLength` 80, less 4).
const ONE_PIECE: usize = 76;

const BREAK_LENGTH: usize = 80;
/// `maxStringLength`.
const MOST_UNITS: usize = 10_000;
/// `compact`: 3, times 4 columns.
const MOST_COLUMNS: f64 = 12.0;
const MOST_ITEMS: usize = 100;
/// `compact`: a container with fewer levels than this inside it may stand on one line.
const COMPACT: usize = 3;
/// `depth`.
const MOST_DEPTH: usize = 2;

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

/// `util.inspect(value)` of a JSON value, with Node's defaults: two levels of nesting are shown,
/// and a hundred items of a list.
pub fn inspect_value(value: &Value) -> String {
    format_value(value, 0, 0, &mut 0)
}

/// `value` written `indentation` columns in, `depth` containers down. `entered` is left holding
/// the depth of the last container that was gone into, which decides whether the ones around it
/// may stand on one line.
fn format_value(value: &Value, indentation: usize, depth: usize, entered: &mut usize) -> String {
    match value {
        Value::String(s) if s.len() > MOST_UNITS => {
            let more = s.len() - MOST_UNITS;
            let start = JsString::from_units(s.units()[..MOST_UNITS].to_vec());
            let shown = format_value(&Value::String(start), indentation, depth, entered);
            format!(
                "{shown}... {more} more character{}",
                if more > 1 { "s" } else { "" }
            )
        }
        Value::String(s) if s.len() + indentation + 4 > BREAK_LENGTH => {
            let lines: Vec<String> = s
                .units()
                .split_inclusive(|&u| u == u16::from(b'\n'))
                .map(|line| inspect_js(&JsString::from_units(line.to_vec())))
                .collect();
            lines.join(&format!(" +\n{}", " ".repeat(indentation + 2)))
        }
        Value::String(s) => inspect_js(s),
        Value::Number(n) if *n == 0.0 && n.is_sign_negative() => "-0".to_owned(),
        Value::Number(n) => number_to_string(*n),
        Value::Null => "null".to_owned(),
        Value::Undefined => "undefined".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Array(items) if items.is_empty() => "[]".to_owned(),
        Value::Object(members) if members.is_empty() => "{}".to_owned(),
        Value::Array(_) if depth > MOST_DEPTH => "[Array]".to_owned(),
        Value::Object(_) if depth > MOST_DEPTH => "[Object]".to_owned(),
        Value::Array(items) => {
            *entered = depth;
            let mut output: Vec<String> = items
                .iter()
                .take(MOST_ITEMS)
                .map(|item| format_value(item, indentation + 2, depth + 1, entered))
                .collect();
            if let Some(more) = items.len().checked_sub(MOST_ITEMS).filter(|n| *n > 0) {
                let s = if more > 1 { "s" } else { "" };
                output.push(format!("... {more} more item{s}"));
            }
            let lines = (output.len() > 6)
                .then(|| group(&output, items, indentation))
                .flatten()
                .filter(|lines| lines.len() != output.len());
            let one_line = *entered - depth < COMPACT;
            match lines {
                Some(lines) => reduce(&lines, ["[", "]"], indentation, false),
                None => reduce(&output, ["[", "]"], indentation, one_line),
            }
        }
        Value::Object(members) => {
            *entered = depth;
            let output: Vec<String> = members
                .iter()
                .map(|(key, value)| {
                    let value = format_value(value, indentation + 2, depth + 1, entered);
                    format!("{}: {value}", member_name(key))
                })
                .collect();
            let one_line = *entered - depth < COMPACT;
            reduce(&output, ["{", "}"], indentation, one_line)
        }
    }
}

/// A name that is an identifier stands bare, any other is quoted.
fn member_name(name: &JsString) -> String {
    let text = name.to_string_lossy();
    let mut chars = text.chars();
    let bare = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    match text.as_str() {
        "__proto__" => "['__proto__']".to_owned(),
        _ if bare => text,
        _ => quoted(name.units()),
    }
}

/// On one line where that is allowed and fits, else a line an entry.
fn reduce(output: &[String], braces: [&str; 2], indentation: usize, one_line: bool) -> String {
    let width: usize = output.iter().map(|e| len16(e) + 2).sum();
    let joined = output.join(", ");
    if one_line && width + indentation + 11 <= BREAK_LENGTH && !joined.contains('\n') {
        return format!("{} {joined} {}", braces[0], braces[1]);
    }
    let line = format!("\n{}", " ".repeat(indentation));
    let entries = output.join(&format!(",{line}  "));
    format!("{}{line}  {entries}{line}{}", braces[0], braces[1])
}

/// `getStringWidth`: the columns a terminal gives `s`.
fn columns_of(s: &str) -> usize {
    let (ascii, rest) = match s.find(|c: char| c >= '\u{7f}') {
        Some(at) => s.split_at(at),
        None => (s, ""),
    };
    let rest: usize = ComposingNormalizerBorrowed::new_nfc()
        .normalize_iter(rest.chars())
        .map(columns_of_char)
        .sum();
    ascii.chars().filter(|c| *c >= ' ').count() + rest
}

fn columns_of_char(c: char) -> usize {
    let none = GeneralCategoryGroup::Control
        .union(GeneralCategoryGroup::Format)
        .union(GeneralCategoryGroup::EnclosingMark)
        .union(GeneralCategoryGroup::NonspacingMark);
    let category = CodePointMapData::<GeneralCategory>::new().get(c);
    match CodePointMapData::<EastAsianWidth>::new().get(c) {
        // The letters of a flag are wide in Node's Unicode 17 and no longer in this crate's data.
        _ if ('\u{1f1e6}'..='\u{1f1ff}').contains(&c) => 2,
        EastAsianWidth::Fullwidth | EastAsianWidth::Wide => 2,
        _ if c != '\u{ad}' && none.contains(category) => 0,
        _ => 1,
    }
}

/// `groupArrayElements`: more than six short entries in columns.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn group(output: &[String], items: &[Value], indentation: usize) -> Option<Vec<String>> {
    let shown = output.len().min(MOST_ITEMS);
    let (entries, more) = output.split_at(shown);
    let widths: Vec<usize> = entries.iter().map(|e| columns_of(e)).collect();
    let total = widths.iter().map(|w| w + 2).sum::<usize>() as f64;
    let longest = widths.iter().copied().max().unwrap_or_default();
    let actual = longest + 2;
    let fits = actual * 3 + indentation < BREAK_LENGTH;
    if !fits || !(total / actual as f64 > 5.0 || longest <= 6) {
        return None;
    }
    let bias = (actual as f64 - total / output.len() as f64).sqrt();
    let biased = (actual as f64 - 3.0 - bias).max(1.0);
    let square = ((2.5 * biased * shown as f64).sqrt() / biased + 0.5).floor();
    let across = ((BREAK_LENGTH - indentation) / actual) as f64;
    let columns = square.min(across).min(MOST_COLUMNS) as usize;
    if columns <= 1 {
        return None;
    }
    let column_width = |column: usize| {
        let widest = widths.iter().skip(column).step_by(columns).max();
        widest.copied().unwrap_or_default() + 2
    };
    let numbers = items
        .iter()
        .take(output.len())
        .all(|i| matches!(i, Value::Number(_)));
    let mut lines = Vec::new();
    for row in entries.chunks(columns) {
        let mut line = String::new();
        for (column, entry) in row.iter().enumerate() {
            let last = column + 1 == row.len();
            let cell = if last {
                entry.clone()
            } else {
                format!("{entry}, ")
            };
            let width = column_width(column) - if last { 2 } else { 0 };
            let padding = " ".repeat(width.saturating_sub(columns_of(&cell)));
            match (numbers, last) {
                (true, _) => line.extend([padding.as_str(), cell.as_str()]),
                (false, true) => line.push_str(&cell),
                (false, false) => line.extend([cell.as_str(), padding.as_str()]),
            }
        }
        lines.push(line);
    }
    lines.extend_from_slice(more);
    Some(lines)
}
