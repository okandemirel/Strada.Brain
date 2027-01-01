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

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn install(version: &str, programs: &[&str]) -> (tempfile::TempDir, String) {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().to_string_lossy().into_owned();
        std::fs::write(
            folder.path().join("package.json"),
            format!("{{\"version\":\"{version}\"}}"),
        )
        .unwrap();
        for version in programs {
            let dir = folder
                .path()
                .join(format!("node_modules/.strada-native/{version}"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("strada"), "").unwrap();
        }
        (folder, root)
    }

    #[test]
    fn a_supervisor_starts_the_program_of_the_version_installed_now() {
        let (_folder, root) = install("2.0.0", &["1.0.0", "2.0.0"]);
        let old = format!("{root}/node_modules/.strada-native/1.0.0/strada");
        let new = format!("{root}/node_modules/.strada-native/2.0.0/strada");
        assert_eq!(child_program(&root, &old, "node"), (new, Vec::new()));
    }

    #[test]
    fn without_a_program_for_the_new_version_the_child_is_node() {
        let (_folder, root) = install("2.0.0", &["1.0.0"]);
        let old = format!("{root}/node_modules/.strada-native/1.0.0/strada");
        assert_eq!(
            child_program(&root, &old, "/n/node"),
            ("/n/node".to_owned(), vec![format!("{root}/dist/index.js")])
        );
    }

    #[test]
    fn a_program_the_package_did_not_install_starts_itself() {
        let (_folder, root) = install("2.0.0", &["2.0.0"]);
        let built = format!("{root}/rust/target/debug/strada");
        assert_eq!(
            child_program(&root, &built, "node"),
            (built.clone(), Vec::new())
        );
    }

    #[test]
    fn a_version_that_names_no_folder_has_no_program() {
        for version in ["../x", "", "-1", "1 0"] {
            let (_folder, root) = install(version, &[]);
            assert_eq!(installed_binary(&root), None, "{version}");
        }
    }
}
