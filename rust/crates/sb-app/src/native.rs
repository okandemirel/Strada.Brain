//! This program as `scripts/native-binary.mjs` installs it: which build it is, where the build of
//! the install's version is, and how a supervisor that outlived an update starts its child.

use std::path::Path;

use sb_js::json::{self, Value};
use sb_js::path;

/// The sole argument that makes the program print the version it was built as.
pub const VERSION_ARGUMENT: &str = "--strada-native-version";

/// Where `scripts/native-binary.mjs` keeps the programs, below the install root.
const STORE: [&str; 2] = ["node_modules", ".strada-native"];

/// `STRADA_BUILD_VERSION` of the build: the package version the release was made from.
pub fn built_version() -> &'static str {
    option_env!("STRADA_BUILD_VERSION").unwrap_or("unknown")
}

/// `installedBinary`: the program of the version `package.json` carries.
pub fn installed_binary(root: &str) -> Option<String> {
    let bytes = std::fs::read(path::join(&[root, "package.json"])).ok()?;
    let package = json::parse(&String::from_utf8_lossy(&bytes)).ok()?;
    let version = package
        .get("version")
        .and_then(Value::as_str)?
        .to_string_lossy();
    let usable = version.starts_with(|c: char| c.is_ascii_alphanumeric())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".+-".contains(c));
    let program = path::join(&[root, STORE[0], STORE[1], &version, "strada"]);
    (usable && Path::new(&program).exists()).then_some(program)
}

/// What a supervisor running as `current` starts in place of itself, and the arguments before
/// its own: the installed program of the version the install has now, Node when an update left
/// none for it, and `current` when it was not installed by the package at all.
pub fn child_program(root: &str, current: &str, node: &str) -> (String, Vec<String>) {
    let store = path::join(&[root, STORE[0], STORE[1]]);
    let installed = current
        .strip_prefix(&store)
        .is_some_and(|rest| rest.starts_with('/'));
    if !installed {
        return (current.to_owned(), Vec::new());
    }
    match installed_binary(root) {
        Some(program) => (program, Vec::new()),
        None => (
            node.to_owned(),
            vec![path::join(&[root, "dist", "index.js"])],
        ),
    }
}
