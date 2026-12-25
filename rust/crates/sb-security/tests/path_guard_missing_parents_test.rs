//! `src/security/path-guard-missing-parents.test.ts`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod paths_common;

use paths_common::*;
use sb_replay::TempDir;

struct Fixture {
    _base: TempDir,
    project: String,
    outside: String,
}

fn fixture() -> Fixture {
    let base = TempDir::new().unwrap();
    let project = base.join("project");
    let outside = base.join("outside");
    mkdirs(&format!("{project}/Assets/Scripts"));
    mkdirs(&outside);
    write(&format!("{outside}/secret.txt"), "secret");
    Fixture {
        _base: base,
        project,
        outside,
    }
}

fn refused_as_outside(project: &str, path: &str) {
    let result = validate(project, path, ALLOW_MISSING);
    assert!(!result.valid, "{path}");
    let error = result.error.unwrap();
    assert!(error.contains("outside the project"), "{error}");
}

#[test]
fn accepts_a_target_several_directories_below_an_existing_one() {
    let f = fixture();
    let target = "Assets/Scripts/Inventory/Models/StockState.cs";
    let result = validate(&f.project, target, ALLOW_MISSING);
    assert!(result.valid);
    assert_eq!(result.full_path, format!("{}/{target}", f.project));
}

#[test]
fn still_rejects_it_without_the_option() {
    let f = fixture();
    let result = validate(&f.project, "Assets/Scripts/New/Deep/File.cs", PLAIN);
    assert!(!result.valid);
    assert_eq!(
        result.error.as_deref(),
        Some("Parent directory does not exist")
    );
}

#[test]
fn rejects_walking_up_out_of_the_project() {
    refused_as_outside(&fixture().project, "../../etc/pwned.txt");
}

#[test]
fn rejects_a_sibling_directory() {
    refused_as_outside(&fixture().project, "../outside/pwned.txt");
}

#[test]
fn rejects_a_deep_path_through_a_symlink_that_escapes() {
    let f = fixture();
    link(&f.outside, &format!("{}/escape", f.project));
    refused_as_outside(&f.project, "escape/new/deep/pwned.txt");
}

#[test]
fn rejects_a_path_that_climbs_out_mid_way() {
    refused_as_outside(&fixture().project, "Assets/../../../pwned.txt");
}

#[test]
fn still_rejects_null_bytes() {
    let f = fixture();
    assert!(!validate(&f.project, "Assets/bad\0.cs", ALLOW_MISSING).valid);
}

#[test]
fn calls_a_path_outside_when_only_the_filesystem_root_exists_above_it() {
    let f = fixture();
    let nowhere = format!(
        "/strada-no-such-dir-{}/deeper/pwned.txt",
        std::process::id()
    );
    for options in [ALLOW_MISSING, PLAIN] {
        let result = validate(&f.project, &nowhere, options);
        assert!(!result.valid);
        let error = result.error.unwrap();
        assert!(error.contains("outside the project"), "{error}");
    }
}

#[test]
fn refuses_blocked_names_even_though_their_parent_does_not_exist_yet() {
    for rel in [
        "Assets/Config/.env",
        "Assets/NewDir/credentials.json",
        "Assets/NewDir/id_rsa",
        "Assets/NewDir/deep/server.key",
        "Assets/NewDir/.ssh/authorized_keys",
        "NewDir/.npmrc",
        "Assets/Config/secrets.json",
        "node_modules/evilpkg/index.js",
    ] {
        let f = fixture();
        let result = validate(&f.project, rel, ALLOW_MISSING);
        assert!(!result.valid, "{rel}");
        assert_eq!(result.error.as_deref(), Some(SENSITIVE), "{rel}");
    }
}

#[test]
fn still_accepts_a_benign_deep_path() {
    let f = fixture();
    let result = validate(
        &f.project,
        "Assets/Modules/Combat/CombatSystem.cs",
        ALLOW_MISSING,
    );
    assert!(result.valid);
}
