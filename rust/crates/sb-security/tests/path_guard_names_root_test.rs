//! `src/security/path-guard-names-root.test.ts`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod paths_common;

use paths_common::*;
use sb_replay::TempDir;

#[test]
fn tells_the_caller_where_inside_is() {
    let root = TempDir::new().unwrap();
    mkdirs(&root.join("Assets"));
    let result = validate(&root.path(), "../../etc", PLAIN);

    assert!(!result.valid);
    assert!(result.error.unwrap().contains(&root.path()));
}

#[test]
fn still_allows_a_path_within_the_project() {
    let root = TempDir::new().unwrap();
    mkdirs(&root.join("Assets"));
    assert!(validate(&root.path(), "Assets", PLAIN).valid);
}
