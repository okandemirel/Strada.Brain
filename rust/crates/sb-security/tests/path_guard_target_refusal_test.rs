//! `src/security/path-guard-target-refusal.test.ts`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod paths_common;

use paths_common::*;
use sb_replay::TempDir;
use sb_security::security::path_guard::{
    PathApi, ValidatePathOptions, is_path_target_refusal, normalize_tool_path_input,
};

fn project() -> TempDir {
    let root = TempDir::new().unwrap();
    mkdirs(&root.join("Packages/Submodules/Strada.Core/Runtime"));
    root
}

fn refusal_of(target: &str, options: ValidatePathOptions, project_root: &str) -> String {
    let result = validate(project_root, target, options);
    assert!(!result.valid, "the guard accepted {target:?}");
    result.error.unwrap_or_default()
}

fn elsewhere() -> String {
    format!(
        "{}/elsewhere/notes.txt",
        std::env::temp_dir().to_string_lossy().trim_end_matches('/')
    )
}

fn recognised(error: &str) -> bool {
    is_path_target_refusal(error).unwrap()
}

#[test]
fn recognises_each_refusal_bare_and_as_a_file_tool_reports_it() {
    let root = project();
    let elsewhere = elsewhere();
    for (case, target, options) in [
        ("a path outside the project", "../outside/notes.txt", PLAIN),
        ("an absolute path outside the project", &elsewhere, PLAIN),
        ("no path at all", "", PLAIN),
        ("a null byte", "notes\0.txt", PLAIN),
        ("a parent that is not there", "missing/dir/notes.txt", PLAIN),
        ("a sensitive file", ".env", PLAIN),
        (
            "a framework package, on write",
            "Packages/Submodules/Strada.Core/Runtime/Patch.cs",
            WRITE,
        ),
    ] {
        let error = refusal_of(target, options, &root.path());

        assert!(recognised(&error), "{case}: {error}");
        assert!(recognised(&format!("Error: {error}")), "{case}: {error}");
    }
}

#[test]
fn recognises_the_refusal_of_an_absolute_path_a_tool_normalises() {
    let root = project();
    let normalized = normalize_tool_path_input(&root.path(), &elsewhere(), PathApi::Posix);
    let error = normalized.unwrap_err();

    assert!(recognised(&format!("Error: {error}")), "{error}");
}

#[test]
fn does_not_count_a_project_root_that_is_not_there() {
    let root = project();
    let error = refusal_of("notes.txt", PLAIN, &root.join("gone"));

    assert_eq!(error, "Project root does not exist");
    assert!(!recognised(&format!("Error: {error}")));
}

#[test]
fn does_not_count_a_tool_that_ran_and_failed() {
    assert!(!recognised("Error: could not write file (ENOTDIR)"));
    assert!(!recognised(
        "FAIL guard.test.ts: expected 'Path resolves outside the project directory'"
    ));
}
