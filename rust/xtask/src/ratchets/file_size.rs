//! `src/file-size-ratchet.test.ts` (docs/contracts/file-size.md) over the Rust sources: a file
//! in [`SIZE_BASELINE`] may keep the length it had and never grow; any other stays at or under
//! [`LIMIT`].

use std::path::Path;

use super::{files_under, is_rust_source, text_of};

pub const LIMIT: usize = 1000;
pub const SLACK: usize = 100;

include!("size_baseline.rs");

/// Lines per source file under `rust/`: its newlines.
#[must_use]
pub fn measure(root: &Path) -> Vec<(String, usize)> {
    files_under(root, "rust", &is_rust_source)
        .into_iter()
        .map(|f| {
            let lines = text_of(root, &f).split('\n').count() - 1;
            (f, lines)
        })
        .collect()
}

fn of(lines: &[(String, usize)], file: &str) -> Option<usize> {
    lines.iter().find(|(f, _)| f == file).map(|(_, n)| *n)
}

/// Files outside the baseline that are over the limit.
#[must_use]
pub fn over(lines: &[(String, usize)], baseline: &[(&str, usize)]) -> Vec<String> {
    lines
        .iter()
        .filter(|(f, n)| *n > LIMIT && !baseline.iter().any(|(b, _)| b == f))
        .map(|(f, n)| format!("{f}: {n}"))
        .collect()
}

/// Baselined files that grew.
#[must_use]
pub fn grown(lines: &[(String, usize)], baseline: &[(&str, usize)]) -> Vec<String> {
    baseline
        .iter()
        .filter(|(f, n)| of(lines, f).unwrap_or(0) > *n)
        .map(|(f, n)| format!("{f}: {n} -> {}", of(lines, f).unwrap_or(0)))
        .collect()
}

/// Baselined files that shrank by [`SLACK`] lines or more.
#[must_use]
pub fn stale(lines: &[(String, usize)], baseline: &[(&str, usize)]) -> Vec<String> {
    baseline
        .iter()
        .filter(|(f, n)| of(lines, f).unwrap_or(0) + SLACK <= *n)
        .map(|(f, n)| {
            let now = of(lines, f).map_or_else(|| "gone".to_owned(), |m| m.to_string());
            format!("{f}: baseline {n}, now {now}")
        })
        .collect()
}
