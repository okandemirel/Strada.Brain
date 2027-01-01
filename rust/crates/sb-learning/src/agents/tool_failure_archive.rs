//! `agents/tool-failure-archive.ts`: the full text of a failed tool result, kept on disk,
//! redacted and bounded.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{ErrorKind, Write};

use sb_js::date::to_iso_string;
use sb_js::json::{self, Value};
use sb_js::{JsError, JsString, path};
use sb_log::api_key_redaction::redact_sensitive_text_js;
use sb_log::runtime_paths::{Env, home_dir};
use sb_log::secret_patterns::{apply_secret_patterns, default_secret_patterns};

use crate::host::date_now;

pub const TOOL_FAILURE_ARCHIVE_DIR: &str = "tool-failures";
/// Inputs are kept for context, not as a second copy of a file the tool wrote.
const INPUT_CHARS: usize = 4_000;
/// Beyond this many files in one day, further failures are not written.
pub const ARCHIVE_DAY_CAP: usize = 500;
/// Day directories older than this are removed.
pub const ARCHIVE_KEEP_DAYS: f64 = 14.0;

/// `os.tmpdir()`.
fn tmp_dir() -> String {
    if cfg!(windows) {
        return sb_log::node_process::windows_tmpdir(sb_log::runtime_paths::env_var);
    }
    let given = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .copied()
        .filter_map(sb_log::runtime_paths::env_var_os)
        .map(|v| v.to_string_lossy().into_owned())
        .find(|v| !v.is_empty())
        .unwrap_or_else(|| "/tmp".to_owned());
    match given.strip_suffix('/') {
        Some(cut) if sb_js::len16(&given) > 1 => cut.to_owned(),
        _ => given,
    }
}

/// The archive's root: `STRADA_TOOL_FAILURE_DIR`, else under vitest the run's temp root, else
/// `~/.strada`.
pub fn tool_failure_archive_root(env: &Env) -> String {
    let set = |name: &str| env.get(name).filter(|v| !v.is_empty());
    if let Some(dir) = set("STRADA_TOOL_FAILURE_DIR") {
        return dir.clone();
    }
    if set("VITEST").is_some() {
        return path::join(&[&tmp_dir(), "strada-tool-failures"]);
    }
    let home = env.get("STRADA_HOME").cloned().unwrap_or_else(home_dir);
    path::join(&[&home, ".strada", TOOL_FAILURE_ARCHIVE_DIR])
}

#[derive(Clone, Debug)]
pub struct ArchivedToolFailure {
    pub tool: String,
    pub chat_id: String,
    /// `None` is `undefined`.
    pub input: Option<Value>,
    /// The result as the tool returned it, before any truncation for the model.
    pub content: JsString,
    /// Epoch milliseconds; now when not given.
    pub at: Option<f64>,
}

thread_local! {
    /// The day each root was last pruned for.
    static PRUNED_ROOT_DAY: RefCell<HashMap<String, String>> = RefCell::default();
}

fn day_of(iso: &str) -> String {
    sb_js::slice16(iso, 0, Some(10)).into_owned()
}

fn is_day(name: &str) -> bool {
    sb_js::len16(name) == 10
        && name.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        })
}

/// Removes day directories older than [`ARCHIVE_KEEP_DAYS`]; once per root per day.
fn prune_old_days(root: &str, today: f64, iso: &str) -> Option<()> {
    let day = day_of(iso);
    let done = PRUNED_ROOT_DAY
        .with_borrow_mut(|held| held.insert(root.to_owned(), day.clone()).as_ref() == Some(&day));
    if done {
        return Some(());
    }
    // `toISOString` of the cutoff throws past the dates there are; nothing catches it here.
    let cutoff = day_of(&to_iso_string(today - ARCHIVE_KEEP_DAYS * 86_400_000.0)?);
    let Ok(entries) = std::fs::read_dir(root) else {
        return Some(());
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_day(&name) && name < cutoff {
            remove_tree(&path::join(&[root, &name]));
        }
    }
    Some(())
}

/// `rmSync(path, { recursive: true, force: true })`, best effort.
fn remove_tree(target: &str) {
    let Ok(found) = std::fs::symlink_metadata(target) else {
        return;
    };
    let _ = if found.is_dir() {
        std::fs::remove_dir_all(target)
    } else {
        std::fs::remove_file(target)
    };
}

/// The logger's pattern set, without its 8 KB cut.
fn redact(text: &JsString) -> Result<JsString, JsError> {
    let keys = redact_sensitive_text_js(text)?;
    Ok(apply_secret_patterns(&keys, default_secret_patterns(), 9_007_199_254_740_991.0)?.content)
}

/// One file per failure; its path, or `None` when the day is at its cap or the disk refused.
/// Throws only for a time that is no date, or a redaction that cannot run.
pub fn archive_tool_failure(
    failure: &ArchivedToolFailure,
    root: &str,
) -> Result<Option<String>, JsError> {
    let at = failure.at.unwrap_or_else(date_now);
    let at = at.trunc();
    let Some(iso) = to_iso_string(at) else {
        return Err(JsError {
            kind: sb_js::ErrorKind::RangeError,
            message: "Invalid time value".to_owned(),
        });
    };
    let day = day_of(&iso);
    let millis = at.rem_euclid(1000.0) as u16;
    let stamp = format!(
        "{}-{millis:03}",
        sb_js::slice16(&iso, 11, Some(19)).replace(':', "")
    );
    let safe_tool: String = failure
        .tool
        .encode_utf16()
        .map(|u| match char::from_u32(u32::from(u)) {
            Some(c) if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') => c,
            _ => '_',
        })
        .collect();
    let dir = path::join(&[root, &day]);
    let file = path::join(&[&dir, &format!("{stamp}-{safe_tool}.txt")]);

    let input = match &failure.input {
        Some(value) => match json::stringify_pretty(value, "  ") {
            Ok(text) => JsString::from(text),
            Err(_) => JsString::from("[object Object]"),
        },
        None => JsString::from("undefined"),
    };
    // Redacted before truncating: a key straddling the cut would keep its head.
    let mut input = redact(&input)?;
    if input.len() > INPUT_CHARS {
        let more = input.len() - INPUT_CHARS;
        input = input.slice(0, Some(INPUT_CHARS as i64));
        input.push_str(&format!("\n… ({more} more chars)"));
    }
    let content = redact(&failure.content)?;
    let mut body = JsString::from(format!(
        "tool: {}\nchatId: {}\nat: {iso}\n\n== input ==\n",
        failure.tool, failure.chat_id
    ));
    body.push(&input);
    body.push_str(&format!("\n\n== result ({} chars) ==\n", content.len()));
    body.push(&content);
    body.push_str("\n");

    Ok(write_new(
        root,
        at,
        &iso,
        &dir,
        &file,
        body.to_string_lossy().as_bytes(),
    ))
}

fn write_new(root: &str, at: f64, iso: &str, dir: &str, file: &str, body: &[u8]) -> Option<String> {
    prune_old_days(root, at, iso)?;
    std::fs::create_dir_all(dir).ok()?;
    if std::fs::read_dir(dir).ok()?.count() >= ARCHIVE_DAY_CAP {
        return None;
    }
    // Same tool, same millisecond: never overwrite, suffix.
    for n in 0..100 {
        let candidate = if n == 0 {
            file.to_owned()
        } else {
            format!("{}-{n}.txt", file.strip_suffix(".txt").unwrap_or(file))
        };
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        match options.open(&candidate) {
            Ok(mut opened) => {
                opened.write_all(body).ok()?;
                return Some(candidate);
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    None
}
