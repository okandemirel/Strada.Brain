//! `tests/helpers/checkout-runtime-entries.ts`: what the runtime writes for itself (`.strada`,
//! `.strada-memory`, `.strada-update.lock`), as a test run finds it in the checkout it stands in.

use std::collections::BTreeSet;
use std::io::{self, ErrorKind};
use std::path::Path;

const RUNTIME_ENTRY: &str = ".strada";

/// Every runtime entry directly in `dir`, and everything inside one to any depth, as
/// `/`-separated paths relative to `dir`. An entry that vanishes while it is listed is left out;
/// a `dir` that does not exist has none.
pub fn runtime_entries_in(dir: &Path) -> io::Result<BTreeSet<String>> {
    let mut entries = BTreeSet::new();
    let names = match names_in(dir) {
        Ok(names) => names,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(entries),
        Err(error) => return Err(error),
    };
    for name in names.into_iter().filter(|n| n.starts_with(RUNTIME_ENTRY)) {
        entries.insert(name.clone());
        match nested(&dir.join(&name)) {
            Ok(found) => entries.extend(found.into_iter().map(|rest| format!("{name}/{rest}"))),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(entries)
}

fn names_in(dir: &Path) -> io::Result<Vec<String>> {
    std::fs::read_dir(dir)?
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
        .collect()
}

/// Everything under `path`, if it is a folder: `readdirSync(path, { recursive: true })`.
fn nested(path: &Path) -> io::Result<Vec<String>> {
    let mut found = Vec::new();
    if !std::fs::metadata(path)?.is_dir() {
        return Ok(found);
    }
    let mut folders = vec![String::new()];
    while let Some(folder) = folders.pop() {
        for name in names_in(&path.join(&folder))? {
            let relative = if folder.is_empty() {
                name
            } else {
                format!("{folder}/{name}")
            };
            if std::fs::metadata(path.join(&relative)).is_ok_and(|at| at.is_dir()) {
                folders.push(relative.clone());
            }
            found.push(relative);
        }
    }
    Ok(found)
}

/// The runtime entries in `dir` now that `before` did not have, deepest only: a new
/// `.strada-memory` holding a new `probe.db` is `.strada-memory/probe.db`. Empty exactly when
/// nothing is new.
pub fn new_runtime_entries(dir: &Path, before: &BTreeSet<String>) -> io::Result<Vec<String>> {
    let added: Vec<String> = runtime_entries_in(dir)?
        .into_iter()
        .filter(|entry| !before.contains(entry))
        .collect();
    let mut deepest: Vec<String> = added
        .iter()
        .filter(|entry| {
            let inside = format!("{entry}/");
            !added.iter().any(|other| other.starts_with(&inside))
        })
        .cloned()
        .collect();
    deepest.sort_by(|a, b| sb_js::cmp16(a, b));
    Ok(deepest)
}

/// Why a test file fails when it ends with `leaked` (absolute paths) in the checkout.
pub fn leaked_entries_message(leaked: &[String]) -> String {
    format!(
        "This test file left {} in the checkout it runs from; .gitignore hides them from git status. \
A relative default (.strada-memory/…) resolves against the working directory, and a vault or lock built \
from the install root lands beside the source: give the test a path inside its own temp folder. \
Measured: runtime entries that appeared between this file's setup and its end. Not measured: an entry \
that was already there (delete it after the fix, or this check stays blind to it), and which file wrote \
it — files in other workers share this checkout, so if this one does not write it, run it alone to \
confirm. docs/contracts/clean-checkout.md",
        leaked.join(", ")
    )
}
