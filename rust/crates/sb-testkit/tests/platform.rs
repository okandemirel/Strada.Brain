//! What the system decides: `/proc` and the kernel's permission checks.
#![allow(clippy::unwrap_used)]

use sb_replay::TempDir;
use sb_testkit::tests::helpers::open_handles::{descriptors_observable, open_descriptors_on};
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
