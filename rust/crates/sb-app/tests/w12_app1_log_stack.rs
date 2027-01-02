//! A start that fails on something that is no `AppError` is logged with a `stack`, as the
//! original's line has one.

#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::process::{Command, Stdio};

use sb_js::json::{self, Value};
use sb_replay::TempDir;

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.as_object().and_then(|o| o.get(key)).unwrap()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

#[test]
fn an_unexpected_startup_error_is_logged_with_a_stack() {
    let dir = TempDir::new().unwrap();
    let home = std::fs::canonicalize(dir.join("")).unwrap();
    let home = home.to_string_lossy().into_owned();
    let root = format!("{home}/root");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(format!("{root}/.strada"), "").unwrap();
    std::fs::write(
        format!("{home}/package.json"),
        "{\"name\":\"strada-brain\",\"version\":\"9.9.9\"}",
    )
    .unwrap();
    let log = format!("{home}/strada.log");
    let ran = Command::new(env!("CARGO_BIN_EXE_strada"))
        .args(["start", "--channel", "cli"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &home)
        .env("STRADA_HOME", &root)
        .env("STRADA_SOURCE_CHECKOUT", "false")
        .env("STRADA_ENGINE", "rust")
        .env("STRADA_NATIVE_ENTRY", "dist")
        .env("STRADA_NATIVE_ROOT", &home)
        .env("LOG_FILE", &log)
        .env("ANTHROPIC_API_KEY", "invented")
        .env("PROVIDER_CHAIN", "claude")
        .env("UNITY_PROJECT_PATH", &home)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    let cases = sb_replay::load(&std::path::PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-app/W12-APP1/log-stack.json"
    )))
    .unwrap();
    let sb_replay::Outcome::Ok(expected) = &cases[0].expect else {
        panic!("no answer recorded");
    };
    let lines = std::fs::read_to_string(&log).unwrap();
    let line = lines
        .lines()
        .filter_map(|l| json::parse(l).ok())
        .find(|l| text(field(l, "message")) == "Unexpected error during startup")
        .unwrap_or_else(|| panic!("no line: {lines}"));
    let place = |t: String| t.replace(&home, "<home>");
    let mut keys: Vec<String> = line
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, _)| k.to_string_lossy())
        .collect();
    keys.sort();
    let Value::Array(expected_keys) = field(expected, "keys") else {
        panic!("no keys");
    };
    assert_eq!(keys, expected_keys.iter().map(text).collect::<Vec<_>>());
    assert_eq!(
        place(text(field(&line, "error"))),
        text(field(expected, "error"))
    );
    let stack = place(text(field(&line, "stack")));
    assert_eq!(
        stack.lines().next().unwrap(),
        text(field(expected, "stackBegins"))
    );
    assert!(
        stack
            .lines()
            .nth(1)
            .is_some_and(|l| l.starts_with("    at ")),
        "{stack}"
    );
}
