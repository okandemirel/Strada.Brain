//! The program's own version, which an install asks it for.
#![allow(clippy::unwrap_used)]

use std::process::Command;

#[test]
fn the_sole_version_argument_prints_the_build_version() {
    let done = Command::new(env!("CARGO_BIN_EXE_strada"))
        .arg("--strada-native-version")
        .env("STRADA_ENGINE", "rust")
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
    assert_eq!(
        String::from_utf8_lossy(&done.stdout),
        format!("{}\n", sb_app::native::built_version())
    );
}
