//! `src/daemon/deployment/validate-script-path.realfs.test.ts`.
#![allow(clippy::unwrap_used)]

mod deploy_common;

use deploy_common::script_at;
use sb_daemon::daemon::deployment::validate_script_path::validate_script_path;
use sb_js::path::join;
use sb_log::node_fs::symlink;
use sb_replay::TempDir;

#[test]
fn accepts_a_script_inside_the_root_however_the_root_is_spelled() {
    let base = TempDir::new().unwrap();
    let real = join(&[&base.path(), "project"]);
    std::fs::create_dir_all(join(&[&real, "scripts"])).unwrap();
    let script = script_at(&join(&[&real, "scripts", "deploy.sh"]), "exit 0", true);
    let alias = join(&[&base.path(), "alias"]);
    symlink(&real, &alias).unwrap();
    assert_eq!(
        validate_script_path("scripts/deploy.sh", &alias).unwrap(),
        script
    );
}

#[test]
fn still_refuses_a_script_whose_real_path_leaves_the_root() {
    let base = TempDir::new().unwrap();
    let root = join(&[&base.path(), "project"]);
    std::fs::create_dir_all(&root).unwrap();
    let outside = script_at(&join(&[&base.path(), "outside.sh"]), "exit 0", true);
    symlink(&outside, &join(&[&root, "deploy.sh"])).unwrap();
    let error = validate_script_path("deploy.sh", &root).unwrap_err();
    assert!(error.message.contains("traversal via symlink"));
}
