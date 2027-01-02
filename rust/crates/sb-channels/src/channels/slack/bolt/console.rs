//! The console lines `@slack/bolt`, `@slack/web-api` and `@slack/socket-mode` print themselves:
//! the channel gives them no logger, so their own writes to the console at INFO.

use std::sync::atomic::{AtomicUsize, Ordering};

use sb_js::inspect_str;
use sb_log::patient::{console_error, console_log};

/// `console.info`, `console.warn` or `console.error`.
#[derive(Clone, Copy)]
pub(crate) enum Level {
    Info,
    Warn,
    Error,
}

/// The name of `app.client`'s logger, which is the app's.
pub(crate) const APP: &str = "bolt-app";
/// The receivers' logger has no name.
pub(crate) const RECEIVER: &str = "";

/// `socket-mode`'s loggers are numbered through the process.
static SOCKET_MODE_LOGGERS: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn socket_mode_name(class: &str) -> String {
    let id = SOCKET_MODE_LOGGERS.fetch_add(1, Ordering::Relaxed);
    format!("socket-mode:{class}:{id}")
}

pub(crate) fn line(level: Level, name: &str, text: &str) {
    let (label, write): (_, fn(&str)) = match level {
        Level::Info => ("[INFO] ", console_log),
        Level::Warn => ("[WARN] ", console_error),
        Level::Error => ("[ERROR] ", console_error),
    };
    // `console.info(label, this.name, ...msg)`.
    let line = format!("{label} {name} {text}");
    #[cfg(any(test, feature = "test-hooks"))]
    if test_hooks::captured(&line, matches!(level, Level::Info)) {
        return;
    }
    write(&line);
}

/// `util.inspect` of an array of short strings.
pub(crate) fn inspect_strings(items: &[String]) -> String {
    // `maxArrayLength` is 100.
    let mut shown: Vec<String> = items.iter().take(100).map(|i| inspect_str(i)).collect();
    let listed = shown.len();
    let more = items.len() - listed;
    if more > 0 {
        let s = if more == 1 { "" } else { "s" };
        shown.push(format!("... {more} more item{s}"));
    }
    if shown.is_empty() {
        return "[]".to_owned();
    }
    let entries = shown.len();
    if entries > 6 {
        shown = in_columns(shown, listed);
    }
    // One line where the entries, a comma and a space each, stay within 69 units. Columns are
    // never put on one line.
    let width: usize = shown.iter().map(|s| sb_js::len16(s) + 2).sum();
    if shown.len() == entries && width <= 69 {
        format!("[ {} ]", shown.join(", "))
    } else {
        format!("[\n  {}\n]", shown.join(",\n  "))
    }
}

/// `groupArrayElements` of `util.inspect` at `breakLength` 80: the first `listed` of `output` in
/// rows, where they are many and of like length; what follows them keeps a row of its own.
fn in_columns(output: Vec<String>, listed: usize) -> Vec<String> {
    let lengths: Vec<usize> = output
        .iter()
        .take(listed)
        .map(|s| sb_js::len16(s))
        .collect();
    let longest = lengths.iter().copied().max().unwrap_or(0);
    let total: usize = lengths.iter().map(|length| length + 2).sum();
    let widest = longest + 2;
    if widest * 3 >= 80 || (total as f64 / widest as f64 <= 5.0 && longest > 6) {
        return output;
    }
    let bias = (widest as f64 - total as f64 / output.len() as f64).sqrt();
    let biased = (widest as f64 - 3.0 - bias).max(1.0);
    let square = ((2.5 * biased * listed as f64).sqrt() / biased + 0.5).floor() as usize;
    let columns = square.min(80 / widest).min(12);
    if columns <= 1 {
        return output;
    }
    let column_width: Vec<usize> = (0..columns)
        .map(|column| {
            let of_column = lengths.iter().skip(column).step_by(columns);
            of_column.copied().max().unwrap_or(0) + 2
        })
        .collect();
    let mut rows = Vec::new();
    for (row, cells) in output
        .iter()
        .take(listed)
        .collect::<Vec<_>>()
        .chunks(columns)
        .enumerate()
    {
        let mut line = String::new();
        for (column, cell) in cells.iter().enumerate() {
            line.push_str(cell);
            if column + 1 < cells.len() {
                line.push_str(", ");
                let pad = column_width[column] - lengths[row * columns + column] - 2;
                line.extend(std::iter::repeat_n(' ', pad));
            }
        }
        rows.push(line);
    }
    rows.extend(output.into_iter().skip(listed));
    rows
}

#[cfg(any(test, feature = "test-hooks"))]
pub mod test_hooks {
    use std::cell::RefCell;
    use std::sync::atomic::Ordering;

    thread_local! {
        static LINES: RefCell<Option<Vec<(bool, String)>>> = const { RefCell::new(None) };
    }

    /// Keeps this thread's lines, as `(to standard output, line)`, and numbers loggers anew.
    pub fn capture() {
        super::SOCKET_MODE_LOGGERS.store(0, Ordering::Relaxed);
        LINES.set(Some(Vec::new()));
    }

    /// The lines since [`capture`].
    pub fn taken() -> Vec<(bool, String)> {
        LINES.take().unwrap_or_default()
    }

    pub(super) fn captured(line: &str, out: bool) -> bool {
        LINES.with_borrow_mut(|lines| {
            lines
                .as_mut()
                .map(|lines| lines.push((out, line.to_owned())))
                .is_some()
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use sb_js::json::{self, Value};

    /// `util.inspect` of `fixtures/sb-net/W12-NET1/warning.ts`.
    #[test]
    fn lists_are_laid_out_as_the_original_lays_them_out() {
        let recorded = sb_replay::fixture_str!("sb-net/W12-NET1/warning.json");
        let recorded = json::parse(recorded).unwrap();
        let word = |v: &Value| v.as_str().unwrap().to_string_lossy();
        for case in recorded.get("lists").and_then(Value::as_array).unwrap() {
            let case = case.as_array().unwrap();
            let items: Vec<String> = case[0].as_array().unwrap().iter().map(word).collect();
            assert_eq!(super::inspect_strings(&items), word(&case[1]), "{items:?}");
        }
    }
}
