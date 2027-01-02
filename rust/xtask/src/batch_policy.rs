//! `scripts/vitest-batch-policy.mjs`: every batch runs, then the run reports.

use sb_js::json::Value;

use crate::support::{present, re, split, string_of};

/// A failing test; `test` is absent when the file itself failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failed {
    pub file: String,
    pub test: Option<String>,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct Outcome {
    pub exit_code: i32,
    pub failures: Vec<Failed>,
}

impl From<i32> for Outcome {
    fn from(exit_code: i32) -> Self {
        Outcome {
            exit_code,
            failures: Vec::new(),
        }
    }
}

/// Most failures listed in the summary; the per-batch output has the rest.
pub const MAX_LISTED_FAILURES: usize = 400;
const MAX_MESSAGE_CHARS: i64 = 240;

pub trait Log {
    fn log(&mut self, line: &str);
    fn error(&mut self, line: &str);
}

impl Log for crate::support::Ctx<'_> {
    fn log(&mut self, line: &str) {
        crate::support::Ctx::log(self, line);
    }
    fn error(&mut self, line: &str) {
        crate::support::Ctx::error(self, line);
    }
}

/// Runs each batch and returns the exit code of the whole run: 0 when every batch passed,
/// otherwise the first failing batch's. An `Err` (a batch killed by a signal) is a failed batch.
pub fn run_all_batches<L: Log + ?Sized>(
    batches: &[Vec<String>],
    mut run: impl FnMut(&[String]) -> std::result::Result<Outcome, String>,
    log: &mut L,
) -> i32 {
    let mut failed = Vec::new();
    let mut failures = Vec::new();
    for (index, batch) in batches.iter().enumerate() {
        log.log(&format!(
            "\n[vitest-batch] {}/{} ({} files)",
            index + 1,
            batches.len(),
            batch.len()
        ));
        let (exit_code, reason) = match run(batch) {
            Ok(outcome) => {
                failures.extend(outcome.failures);
                (outcome.exit_code, String::new())
            }
            Err(message) => (1, format!(" ({message})")),
        };
        if exit_code != 0 {
            failed.push((index + 1, batch.len(), exit_code, reason));
        }
    }
    let Some(&(_, _, first, _)) = failed.first() else {
        log.log(&format!(
            "\n[vitest-batch] all {} batches passed",
            batches.len()
        ));
        return 0;
    };
    log.error(&format!(
        "\n[vitest-batch] {} of {} batches FAILED:",
        failed.len(),
        batches.len()
    ));
    for (number, files, exit_code, reason) in &failed {
        log.error(&format!(
            "  batch {number}/{} ({files} files) exited {}{reason}",
            batches.len(),
            crate::support::exit_code(*exit_code)
        ));
    }
    if failures.is_empty() {
        log.error(
            "[vitest-batch] each failing test file is marked FAIL in its batch's output above.",
        );
    } else {
        for line in format_failures(&failures) {
            log.error(&line);
        }
    }
    first
}

/// The end-of-run list of failing tests, grouped by file.
#[must_use]
pub fn format_failures(failures: &[Failed]) -> Vec<String> {
    let mut by_file: Vec<(&str, Vec<&Failed>)> = Vec::new();
    let mut at = std::collections::HashMap::new();
    for failure in failures {
        let i = *at.entry(failure.file.as_str()).or_insert_with(|| {
            by_file.push((failure.file.as_str(), Vec::new()));
            by_file.len() - 1
        });
        if let Some((_, list)) = by_file.get_mut(i) {
            list.push(failure);
        }
    }
    let mut lines = vec![format!(
        "[vitest-batch] {} failing test(s) in {} file(s):",
        failures.len(),
        by_file.len()
    )];
    by_file.sort_by(|(a, _), (b, _)| sb_js::locale_compare(a, b));
    let newline = re(r"\r?\n", "");
    let mut listed = 0;
    for (file, list) in by_file {
        if listed >= MAX_LISTED_FAILURES {
            break;
        }
        lines.push(format!("  {file}"));
        for failure in list {
            if listed >= MAX_LISTED_FAILURES {
                break;
            }
            listed += 1;
            let first = split(&newline, &failure.message)
                .into_iter()
                .find(|l| !sb_js::trim(l).is_empty())
                .unwrap_or_default();
            let message = sb_js::slice16(sb_js::trim(&first), 0, Some(MAX_MESSAGE_CHARS));
            let test = failure.test.as_deref().unwrap_or("(file failed to run)");
            lines.push(format!("    - {test}: {message}"));
        }
    }
    if listed < failures.len() {
        lines.push(format!(
            "  ... and {} more; see each batch's output above.",
            failures.len() - listed
        ));
    }
    lines
}

/// The failures in a vitest JSON report, with file paths relative to the root and forward slashes.
#[must_use]
pub fn failures_from_json_report(
    report: &Value,
    relative_to: impl Fn(&str) -> String,
) -> Vec<Failed> {
    let text = |v: Option<&Value>| present(v).map_or_else(String::new, |v| string_of(Some(v)));
    let status = |v: &Value| {
        v.get("status")
            .and_then(Value::as_str)
            .map(sb_js::JsString::to_string_lossy)
    };
    let mut out = Vec::new();
    let results = report
        .get("testResults")
        .and_then(Value::as_array)
        .unwrap_or_default();
    for result in results {
        if !matches!(result, Value::Object(_) | Value::Array(_)) {
            continue;
        }
        let file = relative_to(&text(result.get("name"))).replace('\\', "/");
        let failed: Vec<&Value> = result
            .get("assertionResults")
            .and_then(Value::as_array)
            .unwrap_or_default()
            .iter()
            .filter(|a| status(a).as_deref() == Some("failed"))
            .collect();
        for test in &failed {
            let message = test
                .get("failureMessages")
                .and_then(Value::as_array)
                .and_then(<[Value]>::first);
            let name = present(test.get("fullName")).or_else(|| present(test.get("title")));
            out.push(Failed {
                file: file.clone(),
                test: Some(text(name)),
                message: text(message),
            });
        }
        if failed.is_empty() && status(result).as_deref() == Some("failed") {
            out.push(Failed {
                file,
                test: None,
                message: text(result.get("message")),
            });
        }
    }
    out
}
