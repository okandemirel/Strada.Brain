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
    let shown: Vec<String> = items.iter().map(|i| inspect_str(i)).collect();
    // One line where the entries, a comma and a space each, stay within 69 units.
    let width: usize = shown.iter().map(|s| sb_js::len16(s) + 2).sum();
    if shown.is_empty() {
        "[]".to_owned()
    } else if width <= 69 {
        format!("[ {} ]", shown.join(", "))
    } else {
        format!("[\n  {}\n]", shown.join(",\n  "))
    }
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
