//! The source-tree ratchets and hygiene checks over the Rust tree, as pure functions of a
//! checkout. `cargo xtask checks` runs them; see RECORD-W11-GATE3.md.

pub mod clean_checkout;
pub mod contract_rules;
pub mod contracts;
pub mod crate_edges;
pub mod file_size;
pub mod hygiene;
pub mod path_containment;
pub mod repo_map;

use std::path::{Path, PathBuf};

/// Every file under `<root>/<top>` that `keep` takes, as sorted `/`-separated paths relative to
/// `root`. Build output and packages are not walked.
#[must_use]
pub fn files_under(root: &Path, top: &str, keep: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![top.to_owned()];
    while let Some(folder) = folders.pop() {
        let Ok(listed) = std::fs::read_dir(root.join(&folder)) else {
            continue;
        };
        for entry in listed.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            let relative = if folder.is_empty() {
                name.clone()
            } else {
                format!("{folder}/{name}")
            };
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    if name != "target" && name != "node_modules" && name != ".git" {
                        folders.push(relative);
                    }
                }
                Ok(kind) if kind.is_file() && keep(&relative) => found.push(relative),
                _ => {}
            }
        }
    }
    found.sort_by(|a, b| sb_js::cmp16(a, b));
    found
}

/// The port of `src/tests/`: helpers of the tests, which the original counts as sources.
pub const TEST_HELPERS: &str = "rust/crates/sb-testkit/src/tests/";

/// A Rust source that is not a test: the original's `.ts` less `.test.ts`.
#[must_use]
pub fn is_rust_source(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path.ends_with(".rs")
        && (!path.contains("/tests/") || path.starts_with(TEST_HELPERS))
        && !path.contains("/tests_support/")
        && !name.ends_with("_test.rs")
        && !name.ends_with("_tests.rs")
        && name != "tests.rs"
}

/// `join(root, ...parts)` as Node's `path` joins: an absolute part goes on below the root, and
/// `a/..` is gone before the file system is asked.
#[must_use]
pub fn under(root: &Path, parts: &[&str]) -> PathBuf {
    let root = root.to_string_lossy();
    let all: Vec<&str> = [&*root].into_iter().chain(parts.iter().copied()).collect();
    PathBuf::from(sb_js::path::join(&all))
}

/// The file's text, as `readFileSync(file, "utf8")` reads it; empty when it cannot be read.
fn text_of(root: &Path, file: &str) -> String {
    std::fs::read(root.join(file)).map_or_else(
        |_| String::new(),
        |bytes| String::from_utf8_lossy(&bytes).into_owned(),
    )
}
