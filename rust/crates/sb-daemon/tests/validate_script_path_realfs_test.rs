//! `src/daemon/deployment/validate-script-path.realfs.test.ts`.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

mod deploy_common;

use std::os::unix::fs::symlink;

use deploy_common::script_at;
use sb_daemon::daemon::deployment::validate_script_path::validate_script_path;
use sb_replay::TempDir;

#[test]
fn accepts_a_script_inside_the_root_however_the_root_is_spelled() {
    let base = TempDir::new().unwrap();
    let real = base.join("project");
    std::fs::create_dir_all(format!("{real}/scripts")).unwrap();
    let script = script_at(&format!("{real}/scripts/deploy.sh"), "exit 0", true);
    let alias = base.join("alias");
    symlink(&real, &alias).unwrap();
    assert_eq!(
        validate_script_path("scripts/deploy.sh", &alias).unwrap(),
        script
    );
}

#[test]
fn still_refuses_a_script_whose_real_path_leaves_the_root() {
    let base = TempDir::new().unwrap();
    let root = base.join("project");
    std::fs::create_dir_all(&root).unwrap();
    let outside = script_at(&base.join("outside.sh"), "exit 0", true);
    symlink(outside, format!("{root}/deploy.sh")).unwrap();
    let error = validate_script_path("deploy.sh", &root).unwrap_err();
    assert!(error.message.contains("traversal via symlink"));
}
