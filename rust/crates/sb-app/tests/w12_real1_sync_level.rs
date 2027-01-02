//! `strada sync` with an empty `LOG_LEVEL`: the first line the extraction logs throws, and the
//! command ends there, as the original's does.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_swt1_world;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use w10_swt1_world::Install;

fn sync(level: &str) -> (Option<i32>, String, String) {
    let install = Install::new();
    let home = sb_replay::TempDir::new().unwrap();
    let npm = home.join("npm");
    fs::write(&npm, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&npm, fs::Permissions::from_mode(0o755)).unwrap();
    // A folder the file search takes for a source: it is skipped, with a debug line.
    fs::create_dir_all(home.join("core/Bell.cs")).unwrap();
    let out = Command::new(format!("{}/strada-program", install.root))
        .args(["sync", "--core-path", &home.join("core")])
        .current_dir(&install.root)
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", home.path()))
        .env("HOME", home.path())
        .env("TMPDIR", home.path())
        .env("STRADA_SOURCE_CHECKOUT", "false")
        .env("STRADA_ENGINE", "rust")
        .env("LOG_LEVEL", level)
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn an_empty_log_level_ends_the_sync_at_its_first_log_line() {
    let (status, out, err) = sync("");
    assert_eq!(status, Some(1), "{out}{err}");
    assert!(out.ends_with("Extracting API from: core\n\n"), "{out}");
    assert!(
        err.starts_with("colors[Colorizer.allColors[lookup]] is not a function\n"),
        "{err}"
    );
}

#[test]
fn an_unknown_log_level_does_not() {
    let (_, out, err) = sync("loud");
    assert!(out.contains("Extracted: 0 files, 0 classes"), "{out}{err}");
}
