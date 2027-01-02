//! Port of src/tests/unit/publish-lock-guard.test.ts, and the symlinked-path case that
//! src/tests/integration/entry-guard-symlink.test.ts holds for the guard.

#![allow(clippy::unwrap_used)]

mod common;

use sb_js::json::{self, Value};
use xtask::publish_lock::check_publish_lock;

fn value(text: &str) -> Value {
    json::parse(text).unwrap()
}

fn package(overrides: &str) -> Value {
    value(&format!(
        r#"{{"name":"strada-brain","version":"1.2.3"{overrides}}}"#
    ))
}

fn check(package: &Value, shrinkwrap: Option<&str>) -> Option<String> {
    check_publish_lock(package, shrinkwrap.map(value).as_ref()).unwrap()
}

#[test]
fn lets_a_package_without_overrides_publish_with_no_shrinkwrap() {
    assert_eq!(check(&package(""), None), None);
    assert_eq!(check(&package(r#","overrides":{}"#), None), None);
}

#[test]
fn refuses_to_publish_overrides_without_an_npm_shrinkwrap_json_and_names_them() {
    let overrides = r#","overrides":{"@huggingface/transformers":{"onnxruntime-node":"1.23.2"},"undici":"^6.27.0"}"#;
    let message = check(&package(overrides), None).unwrap();
    assert!(message.contains("@huggingface/transformers, undici"));
    assert!(message.contains("npm shrinkwrap"));
}

#[test]
fn refuses_a_shrinkwrap_written_for_another_version() {
    let message = check(
        &package(r#","overrides":{"undici":"^6.27.0"}"#),
        Some(r#"{"name":"strada-brain","version":"1.2.2"}"#),
    )
    .unwrap();
    assert!(message.contains("stale"));
}

#[test]
fn accepts_a_shrinkwrap_that_matches_this_release() {
    let verdict = check(
        &package(r#","overrides":{"undici":"^6.27.0"}"#),
        Some(r#"{"name":"strada-brain","version":"1.2.3"}"#),
    );
    assert_eq!(verdict, None);
}

#[cfg(unix)]
#[test]
fn check_publish_lock_runs_when_started_by_a_symlinked_path() {
    let world = common::World::new();
    let link = world.base.join("linked-xtask");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_xtask"), &link).unwrap();
    let run = std::process::Command::new(link)
        .arg("check-publish-lock")
        .output()
        .unwrap();
    // It judged the repository's own files, and said what the check says of them.
    let file = |name: &str| std::fs::read_to_string(common::repository().join(name)).ok();
    let message = check(
        &value(&file("package.json").unwrap()),
        file("npm-shrinkwrap.json").as_deref(),
    );
    assert_eq!(run.status.code(), Some(i32::from(message.is_some())));
    let said = message.map_or_else(String::new, |m| format!("check-publish-lock: {m}\n"));
    assert_eq!(String::from_utf8_lossy(&run.stderr), said);
}
