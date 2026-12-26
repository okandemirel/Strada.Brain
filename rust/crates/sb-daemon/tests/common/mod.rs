#![allow(dead_code, clippy::unwrap_used, clippy::string_slice)]

#[allow(dead_code)]
pub mod world;

use std::path::PathBuf;

/// A file of the recorded fixtures of this unit.
pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-daemon/W9-DMN1")
        .join(name)
}

/// A fixture recorded in a time zone is replayed by a process of that zone. True when this
/// process is one; else runs the test again in one and reports its result.
pub fn in_zone(zone: &str, test: &str) -> bool {
    if std::env::var("TZ").ok().as_deref() == Some(zone) {
        return true;
    }
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env("TZ", zone)
        .status()
        .unwrap();
    assert!(status.success(), "{test} fails in {zone}");
    false
}
