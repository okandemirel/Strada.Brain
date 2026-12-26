//! `core/auto-updater-health-check.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod updater_common;

use sb_js::json::{self, Value};
use sb_js::path;
use sb_replay::TempDir;
use updater_common::*;

fn install_root(dist: bool, boot_smoke: bool) -> TempDir {
    let dir = TempDir::new().unwrap();
    if dist {
        write(&dir.join("dist/index.js"), "// built entrypoint");
    }
    if boot_smoke {
        write(&dir.join("scripts/ci/boot-smoke.mjs"), "// smoke");
    }
    dir
}

/// Runs the health check over a runner that fails when `failing`; the calls it saw.
fn health_check(
    dir: TempDir,
    failing: bool,
    check: impl FnOnce(Result<(), String>, Vec<Call>, String) + 'static,
) {
    let state = TempDir::new().unwrap();
    run(async move {
        let calls = Calls::default();
        let mut rig = Rig::new(&dir.path(), &state.path());
        rig.config.notify = false;
        rig.options.command_runner = Some(runner(&calls, move |_| {
            if failing {
                fail("boot smoke failed: /health never answered")
            } else {
                ok("")
            }
        }));
        let result = rig.build().test_health_check().await;
        let calls = calls.borrow().clone();
        check(result.map_err(|e| e.to_string()), calls, dir.path());
    });
}

#[test]
fn runs_the_real_boot_smoke_when_the_script_is_there() {
    health_check(install_root(true, true), false, |_, calls, root| {
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].cmd, "node");
        assert_eq!(
            calls[0].args[0],
            path::join(&[&root, "scripts", "ci", "boot-smoke.mjs"])
        );
        // It must NOT settle for asking the binary its version.
        assert!(!calls[0].args.iter().any(|a| a == "--version"));
    });
}

#[test]
fn fails_the_update_when_the_boot_smoke_fails() {
    health_check(install_root(true, true), true, |result, _, _| {
        assert!(result.unwrap_err().contains("boot smoke"));
    });
}

#[test]
fn falls_back_to_version_only_when_no_boot_smoke_ships_with_the_install() {
    health_check(install_root(true, false), false, |_, calls, root| {
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].args,
            [
                path::join(&[&root, "dist", "index.js"]),
                "--version".to_owned()
            ]
        );
    });
}

#[test]
fn does_nothing_when_there_is_no_build_to_check() {
    health_check(install_root(false, true), false, |_, calls, _| {
        assert!(calls.is_empty());
    });
}

#[test]
fn ships_the_boot_smoke_in_the_published_package_so_npm_installs_get_the_real_check() {
    let text = read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../package.json"
    ));
    let package = json::parse(&text).unwrap();
    assert_eq!(
        package.get("scripts").map(|s| field(s, "smoke:boot")),
        Some("node scripts/ci/boot-smoke.mjs".to_owned())
    );
    let files = package.get("files").and_then(Value::as_array).unwrap();
    assert!(files.iter().any(|f| {
        f.as_str()
            .is_some_and(|f| *f == "scripts/ci/boot-smoke.mjs")
    }));
}
