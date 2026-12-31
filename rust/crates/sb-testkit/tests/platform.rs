//! What the system decides: `/proc` and the kernel's permission checks.
#![allow(clippy::unwrap_used)]

use sb_replay::TempDir;
#[cfg(unix)]
use sb_testkit::test_helpers::create_temp_dir_tracker;
#[cfg(unix)]
use sb_testkit::tests::helpers::local_fixtures::{LOCAL_FIXTURES_DIR, local_fixture_path_in};
use sb_testkit::tests::helpers::open_handles::{descriptors_observable, open_descriptors_on};
#[cfg(unix)]
use sb_testkit::tests::helpers::permission_faults::kernel_enforces_permissions;

#[test]
fn counts_the_descriptors_held_on_a_file_where_proc_shows_them() {
    let dir = TempDir::new().unwrap();
    let file = dir.join("held");
    assert_eq!(open_descriptors_on(&file), 0);
    let one = std::fs::File::create(&file).unwrap();
    let two = std::fs::File::open(&file).unwrap();
    assert_eq!(descriptors_observable(), cfg!(target_os = "linux"));
    let held = if descriptors_observable() { 2 } else { 0 };
    assert_eq!(open_descriptors_on(&file), held);
    // A deleted file is still held.
    std::fs::remove_file(&file).unwrap();
    assert_eq!(open_descriptors_on(&file), held);
    drop((one, two));
    assert_eq!(open_descriptors_on(&file), 0);
}

#[cfg(unix)]
#[test]
fn says_whether_a_closed_file_can_be_read() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new().unwrap();
    let file = dir.join("closed");
    std::fs::write(&file, "x").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert_eq!(kernel_enforces_permissions(), std::fs::read(&file).is_err());
}

/// Runs one test of this file again, in a process of its own with the environment given.
#[cfg(unix)]
fn again(test: &str, set: &[(&str, &str)]) {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", test, "--nocapture"]);
    for name in ["TMPDIR", "TMP", "TEMP"] {
        command.env_remove(name);
    }
    let done = command.envs(set.iter().copied()).output().unwrap();
    let said = String::from_utf8_lossy(&done.stdout);
    assert!(
        done.status.success() && said.contains("1 passed"),
        "{set:?}: {said}{}",
        String::from_utf8_lossy(&done.stderr)
    );
}

#[cfg(unix)]
#[test]
fn a_temporary_directory_is_made_where_node_looks_for_one() {
    if let Ok(expected) = std::env::var("SB_EXPECTED_TEMP") {
        let tracker = create_temp_dir_tracker(Some("chk-"));
        let made = tracker.make_dir(None).unwrap();
        tracker.cleanup().unwrap();
        assert!(made.starts_with(&format!("{expected}/chk-")), "{made}");
        return;
    }
    let here = "a_temporary_directory_is_made_where_node_looks_for_one";
    let dir = TempDir::new().unwrap();
    let own = dir.path();
    let slashed = format!("{own}/");
    again(here, &[("SB_EXPECTED_TEMP", "/tmp")]);
    again(here, &[("SB_EXPECTED_TEMP", "/tmp"), ("TMPDIR", "")]);
    again(
        here,
        &[
            ("SB_EXPECTED_TEMP", &own),
            ("TMPDIR", ""),
            ("TMP", &slashed),
        ],
    );
    again(here, &[("SB_EXPECTED_TEMP", &own), ("TEMP", &own)]);
    again(
        here,
        &[("SB_EXPECTED_TEMP", &own), ("TMPDIR", &own), ("TMP", "/no")],
    );
}

#[cfg(unix)]
#[test]
fn git_is_asked_with_no_input() {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(root) = std::env::var("SB_FAKE_GIT_ROOT") {
        let found = local_fixture_path_in(&format!("{root}/linked"), "run.json");
        let expected = format!("{root}/main/{LOCAL_FIXTURES_DIR}/run.json");
        assert_eq!(found, Some(expected));
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let fixtures = dir.join(&format!("main/{LOCAL_FIXTURES_DIR}"));
    std::fs::create_dir_all(&fixtures).unwrap();
    std::fs::create_dir_all(dir.join("linked")).unwrap();
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::write(format!("{fixtures}/run.json"), "{}").unwrap();
    // A git that refuses to answer over a pipe.
    let git = dir.join("bin/git");
    let script = "#!/bin/sh\n[ -p /dev/stdin ] && exit 1\necho \"$SB_FAKE_GIT_ROOT/main/.git\"\n";
    std::fs::write(&git, script).unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin:/bin", dir.join("bin"));
    again(
        "git_is_asked_with_no_input",
        &[("SB_FAKE_GIT_ROOT", &root), ("PATH", &path)],
    );
}
