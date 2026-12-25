//! What `console.info(message, fields)` prints of `fields`: `util.inspect` of an object of
//! scalars and arrays of scalars.

use sb_js::json::{Value, stringify};
use sb_js::number::number_to_string;
use sb_js::{inspect_str, len16};

const BREAK_LENGTH: usize = 80;
/// `compact`: 3, times 4 columns.
const MOST_COLUMNS: f64 = 12.0;
const MOST_ITEMS: usize = 100;

/// A scalar `indentation` columns in; a text too long for its line is quoted a line at a time.
fn scalar(value: &Value, indentation: usize) -> String {
    match value {
        Value::String(s) if s.len() + indentation + 4 > BREAK_LENGTH => {
            let text = s.to_string_lossy();
            let lines: Vec<String> = text.split_inclusive('\n').map(inspect_str).collect();
            lines.join(&format!(" +\n{}", " ".repeat(indentation + 2)))
        }
        Value::String(s) => inspect_str(&s.to_string_lossy()),
        Value::Number(n) if *n == 0.0 && n.is_sign_negative() => "-0".to_owned(),
        Value::Number(n) => number_to_string(*n),
        other => stringify(other).unwrap_or_default(),
    }
}

/// On one line where that fits, else a line an entry; `grouped` entries are lines already.
fn reduce(output: &[String], braces: [&str; 2], indentation: usize, grouped: bool) -> String {
    let width: usize = output.iter().map(|e| len16(e) + 2).sum();
    let joined = output.join(", ");
    if !grouped && width + indentation + 11 <= BREAK_LENGTH && !joined.contains('\n') {
        return format!("{} {joined} {}", braces[0], braces[1]);
    }
    let line = format!("\n{}", " ".repeat(indentation));
    let entries = output.join(&format!(",{line}  "));
    format!("{}{line}  {entries}{line}{}", braces[0], braces[1])
}

/// `groupArrayElements`: more than six short entries in columns. Widths are counted in UTF-16
/// units.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn group(output: &[String], items: &[Value], indentation: usize) -> Option<Vec<String>> {
    let shown = output.len().min(MOST_ITEMS);
    let (entries, more) = output.split_at(shown);
    let widths: Vec<usize> = entries.iter().map(|e| len16(e)).collect();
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
    let numbers = items.iter().all(|i| matches!(i, Value::Number(_)));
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
            let padding = " ".repeat(width.saturating_sub(len16(&cell)));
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

fn array(items: &[Value]) -> String {
    if items.is_empty() {
        return "[]".to_owned();
    }
    // A property's value is two columns in.
    let indentation = 2;
    let mut output: Vec<String> = items
        .iter()
        .take(MOST_ITEMS)
        .map(|item| scalar(item, indentation + 2))
        .collect();
    if let Some(more) = items.len().checked_sub(MOST_ITEMS).filter(|n| *n > 0) {
        let s = if more > 1 { "s" } else { "" };
        output.push(format!("... {more} more item{s}"));
    }
    let lines = (output.len() > 6)
        .then(|| group(&output, items, indentation))
        .flatten()
        .filter(|lines| lines.len() != output.len());
    match lines {
        Some(lines) => reduce(&lines, ["[", "]"], indentation, true),
        None => reduce(&output, ["[", "]"], indentation, false),
    }
}

/// `util.inspect(fields)`.
pub fn inspect_object(fields: &[(&str, Value)]) -> String {
    let entries: Vec<String> = fields
        .iter()
        .map(|(key, value)| match value {
            Value::Array(items) => format!("{key}: {}", array(items)),
            other => format!("{key}: {}", scalar(other, 2)),
        })
        .collect();
    reduce(&entries, ["{", "}"], 0, false)
}
