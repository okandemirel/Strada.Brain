//! `strada` under a Node of each version, against what `src/index.ts` says and how it ends.

#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt as _;
use std::process::Command;

use sb_js::json::Value;
use sb_replay::TempDir;

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.as_object().and_then(|o| o.get(key)).unwrap()
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(|s| s.to_string_lossy())
}

/// `strada --version` on an install whose Node is `node`.
fn run(install: &str, node: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_strada"))
        .arg("--version")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", install)
        .env("STRADA_HOME", format!("{install}/home"))
        .env("STRADA_ENGINE", "rust")
        .env("STRADA_NODE_PATH", node)
        .env("STRADA_NATIVE_ENTRY", "dist")
        .env("STRADA_NATIVE_ROOT", install)
        .output()
        .unwrap()
}

#[test]
fn a_node_the_original_refuses_is_refused_and_no_node_is_not() {
    let dir = TempDir::new().unwrap();
    let root = std::fs::canonicalize(dir.join("")).unwrap();
    let root = root.to_string_lossy().into_owned();
    std::fs::write(
        format!("{root}/package.json"),
        "{\"name\":\"strada-brain\",\"version\":\"9.9.9\"}",
    )
    .unwrap();
    let cases = sb_replay::load(&std::path::PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-app/W12-APP1/node-version.json"
    )))
    .unwrap();
    for case in &cases {
        let version = text(field(&case.input, "version")).unwrap();
        let node = format!("{root}/node-{version}");
        std::fs::write(
            &node,
            format!("#!/bin/sh\nif [ \"$1\" = -p ]; then echo \"$0\"; else echo v{version}; fi\n"),
        )
        .unwrap();
        std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ran = run(&root, &node);
        let sb_replay::Outcome::Ok(expected) = &case.expect else {
            panic!("{}", case.name);
        };
        let err = String::from_utf8_lossy(&ran.stderr);
        let said = err.lines().find(|l| l.contains("requires Node.js"));
        let code = sb_replay::to_number(field(expected, "code"));
        assert_eq!(
            ran.status.code().map(f64::from),
            Some(code),
            "{version}: {err}"
        );
        assert_eq!(
            said.map(str::to_owned),
            text(field(expected, "refusal")),
            "{version}"
        );
    }
    let without = run(&root, &format!("{root}/no-such-node"));
    assert_eq!(without.status.code(), Some(0), "{:?}", without);
}
