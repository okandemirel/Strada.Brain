//! What the W10-VLT1 tests share.

#![allow(dead_code, clippy::unwrap_used)]

use std::process::Command;

/// Runs `body` in a child of this test program whose environment holds `name=value`, or does not
/// hold `name`: what reads the process's own environment is not changed in place. `test` is the
/// calling test's name.
pub fn with_env(test: &str, name: &str, value: Option<&str>, body: impl FnOnce()) {
    const CHILD: &str = "W10_VLT1_CHILD";
    if std::env::var_os(CHILD).is_some() {
        body();
        return;
    }
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", test]).env(CHILD, "1");
    match value {
        Some(value) => command.env(name, value),
        None => command.env_remove(name),
    };
    let output = command.output().unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{said}");
    assert!(said.contains("1 passed"), "{said}");
}
