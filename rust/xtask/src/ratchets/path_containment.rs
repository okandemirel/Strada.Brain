//! `src/path-containment-ratchet.test.ts` (docs/contracts/path-containment.md) over the Rust
//! sources. "Is this path inside that root?" has one producer; a file in the baseline may keep
//! the count it had, and no other file may hand-roll the check. The counts are a floor: `Path::starts_with`,
//! a bare `starts_with(root)` and a prefix built on one line and tested on the next are not seen.

use std::path::Path;

use sb_js::jsre;

use super::{files_under, is_rust_source, text_of};
use crate::support::units;

pub const PRODUCER: &str = "rust/crates/sb-rt/src/common/path_containment.rs";

/// The shapes the copies are written in. A line counts once however many it holds.
pub const IDIOMS: [&str; 8] = [
    // step.starts_with(".."), step.starts_with("../"), also behind format! and as a raw string
    r##"(?:starts_with|strip_prefix)\(\s*&?(?:format!\(\s*)?(?:r#*)?['"]\.\."##,
    // x.starts_with(&format!("{root}{SEP}")), x.starts_with(&format!("{root}/"))
    r#"(?:starts_with|strip_prefix)\(\s*&?format!\(\s*"\{[^}]*\}(?:/|\\\\|\{[\w:]*(?:SEP|sep|SEPARATOR)\w*\})""#,
    // x.starts_with(&format!("{}{}", root, SEP)), x.starts_with(&format!("{root}{}", SEP))
    r#"(?:starts_with|strip_prefix)\(\s*&?format!\(\s*"\{[^}]*\}\{\}"\s*,[^;]*\b\w*(?:SEP|sep|SEPARATOR)\b"#,
    // x.starts_with(root + sep), x.starts_with(&[root, SEP].concat())
    r"(?:starts_with|strip_prefix)\(\s*&?(?:\[[^\]]*(?:SEP|sep|SEPARATOR)\w*\]|\(?[\w.()]+\s*\+\s*[\w:]*(?:SEP|sep|SEPARATOR)\b)",
    // if root.ends_with(sep) { root } else { root + sep }
    r#"ends_with\(\s*(?:[\w]+::)*(?:SEP|sep|SEPARATOR|MAIN_SEPARATOR)\w*\s*\)"#,
    // a first-segment climb test
    r#"(?:\[0\]\s*[!=]=\s*"\.\."|(?:first\(\)|next\(\))\s*[!=]=\s*Some\(&?"\.\."\))"#,
    // an any-segment climb test
    r#"\.split\(.*(?:any\(|contains\().*"\.\.""#,
    // the same over a parsed path
    r"Component::ParentDir",
];

include!("containment_baseline.rs");

/// Hand-rolled containment lines per file, as [`IDIOMS`] sees them.
#[must_use]
pub fn measure(root: &Path) -> Vec<(String, usize)> {
    let mut comment = jsre::fixed(r"^\s*(\/\/|\*|\/\*)", "");
    let mut idioms: Vec<_> = IDIOMS.iter().map(|i| jsre::fixed(i, "")).collect();
    let mut counts = Vec::new();
    for file in files_under(root, "rust", &is_rust_source) {
        if file == PRODUCER || file.starts_with(super::TEST_HELPERS) {
            continue;
        }
        let mut n = 0;
        for line in text_of(root, &file).split('\n') {
            let line = units(line);
            if comment.test(&line) {
                continue;
            }
            if idioms.iter_mut().any(|re| re.test(&line)) {
                n += 1;
            }
        }
        if n > 0 {
            counts.push((file, n));
        }
    }
    counts
}

fn of(list: &[(&str, usize)], file: &str) -> Option<usize> {
    list.iter().find(|(f, _)| *f == file).map(|(_, n)| *n)
}

/// Files outside the baseline that hand-roll a check.
#[must_use]
pub fn fresh(measured: &[(String, usize)], baseline: &[(&str, usize)]) -> Vec<String> {
    measured
        .iter()
        .filter(|(f, _)| of(baseline, f).is_none())
        .map(|(f, _)| f.clone())
        .collect()
}

/// Baselined files that gained one.
#[must_use]
pub fn grown(measured: &[(String, usize)], baseline: &[(&str, usize)]) -> Vec<String> {
    measured
        .iter()
        .filter_map(|(f, n)| {
            let allowed = of(baseline, f)?;
            (*n > allowed).then(|| format!("{f}: {allowed} -> {n}"))
        })
        .collect()
}

/// Baselined files that lost one: their line is to be lowered.
#[must_use]
pub fn stale(measured: &[(String, usize)], baseline: &[(&str, usize)]) -> Vec<String> {
    baseline
        .iter()
        .filter_map(|(f, n)| {
            let now = measured.iter().find(|(m, _)| m == f).map_or(0, |(_, m)| *m);
            (now < *n).then(|| format!("{f}: baseline {n}, now {now}"))
        })
        .collect()
}
