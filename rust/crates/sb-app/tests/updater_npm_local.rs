//! `core/auto-updater-npm-local.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod updater_common;

use std::cell::RefCell;
use std::rc::Rc;

use sb_app::core::auto_updater::AutoUpdater;
use sb_app::core::update_history::{read_update_history, read_update_hold};
use sb_js::path;
use sb_replay::TempDir;
use updater_common::*;

/// An owner project with strada-brain installed underneath it.
struct Tree {
    owner: TempDir,
    install: String,
}

fn owner_tree(installed: &str) -> Tree {
    let owner = TempDir::new().unwrap();
    let install = owner.join("node_modules/strada-brain");
    write(
        &owner.join("package.json"),
        &format!(
            r#"{{"name":"some-project","version":"9.9.9","dependencies":{{"strada-brain":"^{installed}"}}}}"#
        ),
    );
    write(
        &owner.join("package-lock.json"),
        r#"{"lockfileVersion": 3}"#,
    );
    write(
        &format!("{install}/package.json"),
        &format!(r#"{{"name":"strada-brain","version":"{installed}"}}"#),
    );
    Tree { owner, install }
}

fn litter(root: &str) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".strada-update-backup"))
        .collect();
    found.sort();
    found
}

#[derive(Default)]
struct Opts {
    latest: Option<&'static str>,
    fail_install: bool,
    /// Side effect npm has on the tree before failing (it rewrites manifests).
    on_install: Option<Box<dyn Fn()>>,
    /// Observer run mid-install; unlike `on_install` it does not fail the install.
    on_install_success: Option<Box<dyn Fn()>>,
    state_root: Option<String>,
    unhealthy: bool,
    build_timeout_min: Option<f64>,
}

struct Made {
    updater: AutoUpdater,
    rig: Rig,
    calls: Calls,
    _state: TempDir,
}

fn package_install(call: &Call) -> bool {
    call.cmd == "npm"
        && call.args.first().is_some_and(|a| a == "install")
        && call
            .args
            .get(1)
            .is_some_and(|a| a.starts_with("strada-brain@"))
}

fn make(install: &str, opts: Opts) -> Made {
    // The update lock's state root: a temp dir, not the real ~/.strada.
    let state = TempDir::new().unwrap();
    let mut rig = Rig::new(install, opts.state_root.as_deref().unwrap_or(&state.path()));
    rig.config.build_timeout_min = opts.build_timeout_min;
    // Force the npm-local branch: the global root is somewhere else entirely.
    let elsewhere = path::join(&[&state.path(), "definitely-not-here"]);
    rig.options.global_npm_root_resolver = Some(Rc::new(move || Some(elsewhere.clone())));
    rig.options.health_checker = Some(if opts.unhealthy {
        unhealthy("boot smoke failed: /health never answered")
    } else {
        healthy()
    });
    let calls = Calls::default();
    rig.options.command_runner = Some(runner(&calls, move |call| {
        if call.cmd == "npm" && call.args.first().is_some_and(|a| a == "view") {
            return ok(format!("{}\n", opts.latest.unwrap_or("2.0.0")));
        }
        if package_install(call) {
            if let Some(observe) = &opts.on_install_success {
                observe();
            }
            if let Some(effect) = &opts.on_install {
                effect();
            }
            if opts.fail_install || opts.on_install.is_some() {
                return fail("npm install failed");
            }
        }
        ok("")
    }));
    Made {
        updater: rig.build(),
        rig,
        calls,
        _state: state,
    }
}

fn package_installs(made: &Made) -> Vec<Call> {
    made.calls
        .borrow()
        .iter()
        .filter(|c| package_install(c))
        .cloned()
        .collect()
}

#[test]
fn walks_up_past_node_modules_to_the_package_that_owns_the_install() {
    let tree = owner_tree("1.0.0");
    assert_eq!(
        AutoUpdater::resolve_owning_package_root(&tree.install),
        Some(tree.owner.path())
    );
}

#[test]
fn stops_at_the_nearest_owner_for_a_nested_install() {
    let outer = TempDir::new().unwrap();
    let middle = outer.join("node_modules/some-tool");
    // As `path.join` writes it, which is how the owner is named.
    let middle = sb_js::path::normalize(&middle);
    let install = format!("{middle}/node_modules/strada-brain");
    mkdir(&install);
    write(&outer.join("package.json"), r#"{"name":"outer"}"#);
    write(&format!("{middle}/package.json"), r#"{"name":"some-tool"}"#);
    assert_eq!(
        AutoUpdater::resolve_owning_package_root(&install),
        Some(middle)
    );
}

#[test]
fn keeps_a_plain_project_root_no_node_modules_in_the_path_as_its_own_owner() {
    let dir = TempDir::new().unwrap();
    write(&dir.join("package.json"), r#"{"name":"strada-brain"}"#);
    assert_eq!(
        AutoUpdater::resolve_owning_package_root(&dir.path()),
        Some(dir.path())
    );
}

#[test]
fn returns_null_when_no_package_json_owns_the_tree() {
    let dir = TempDir::new().unwrap();
    let install = dir.join("node_modules/strada-brain");
    mkdir(&install);
    assert_eq!(AutoUpdater::resolve_owning_package_root(&install), None);
}

#[test]
fn installs_with_the_owners_directory_as_cwd_not_the_installed_packages() {
    let tree = owner_tree("1.0.0");
    run(async move {
        let made = make(&tree.install, Opts::default());
        assert!(made.updater.perform_update().await.unwrap());

        let installs = package_installs(&made);
        let install = installs.first().expect("no install ran");
        assert_eq!(install.cwd.as_deref(), Some(tree.owner.path().as_str()));
        assert_ne!(install.cwd.as_deref(), Some(tree.install.as_str()));
    });
}

#[test]
fn leaves_no_backup_directory_behind_after_a_successful_update_round_10_21() {
    let tree = owner_tree("1.0.0");
    run(async move {
        let made = make(&tree.install, Opts::default());
        assert!(made.updater.perform_update().await.unwrap());

        for root in [tree.owner.path(), tree.install.clone()] {
            assert!(litter(&root).is_empty(), "backup litter in {root}");
        }
    });
}

#[test]
fn copies_the_package_tree_into_the_backup_while_the_update_runs_then_removes_it() {
    let tree = owner_tree("1.0.0");
    write(&format!("{}/marker.txt", tree.install), "running copy");
    run(async move {
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();
        let (seeing, owner) = (seen.clone(), tree.owner.path());
        let made = make(
            &tree.install,
            Opts {
                on_install_success: Some(Box::new(move || {
                    seeing.borrow_mut().extend(litter(&owner));
                })),
                ..Opts::default()
            },
        );
        assert!(made.updater.perform_update().await.unwrap());

        assert_eq!(
            *seen.borrow(),
            [
                ".strada-update-backup-node_modules",
                ".strada-update-backup-package-lock.json",
                ".strada-update-backup-package.json",
            ]
        );
        assert!(litter(&tree.owner.path()).is_empty());
    });
}

#[test]
fn rolls_the_owners_manifest_back_when_the_install_fails() {
    let tree = owner_tree("1.0.0");
    let manifest = tree.owner.join("package.json");
    let before = read(&manifest);
    run(async move {
        let at = manifest.clone();
        let made = make(
            &tree.install,
            Opts {
                on_install: Some(Box::new(move || {
                    write(
                        &at,
                        r#"{"name":"some-project","version":"9.9.9","dependencies":{"strada-brain":"^2.0.0"}}"#,
                    );
                })),
                ..Opts::default()
            },
        );
        let message = made.updater.perform_update().await.unwrap_err().to_string();
        assert!(message.contains("npm install failed"), "{message}");

        assert_eq!(read(&manifest), before);
        for root in [tree.owner.path(), tree.install.clone()] {
            assert!(litter(&root).is_empty(), "backup litter in {root}");
        }
    });
}

#[test]
fn compares_versions_first_and_does_not_reinstall_what_the_owner_already_has() {
    let tree = owner_tree("2.0.0");
    run(async move {
        let made = make(&tree.install, Opts::default());
        assert!(!made.updater.perform_update().await.unwrap());
        // Nothing to install is not lock contention.
        assert!(!made.updater.was_locked_out());

        let installs = made
            .calls
            .borrow()
            .iter()
            .filter(|c| c.cmd == "npm" && c.args.first().is_some_and(|a| a == "install"))
            .count();
        assert_eq!(
            installs, 0,
            "installed despite already being at the target version"
        );
        assert!(made.rig.said().contains("2.0.0"));
    });
}

#[test]
fn still_updates_when_the_owners_installed_version_is_behind() {
    let tree = owner_tree("1.9.0");
    run(async move {
        let made = make(&tree.install, Opts::default());
        assert!(made.updater.perform_update().await.unwrap());
        assert!(lines(&made.calls).contains(&"npm install strada-brain@latest".to_owned()));
    });
}

/// Where `strada status` reads this install's records: under the writable state root.
fn records_of(updater: &AutoUpdater, state: &str) -> String {
    let root = updater.get_update_records_root();
    let below = root.strip_prefix(state);
    assert!(
        below.is_some_and(|b| b.starts_with(std::path::is_separator)),
        "{root}"
    );
    root
}

fn last(root: &str) -> sb_js::json::Value {
    read_update_history(root).pop().unwrap()
}

fn shared_state(tree: &Tree, state: &TempDir, opts: Opts) -> Made {
    make(
        &tree.install,
        Opts {
            state_root: Some(state.path()),
            ..opts
        },
    )
}

#[test]
fn records_a_successful_update_in_the_history_strada_status_reads() {
    let tree = owner_tree("1.0.0");
    run(async move {
        let state = TempDir::new().unwrap();
        let made = shared_state(&tree, &state, Opts::default());
        assert!(made.updater.perform_update().await.unwrap());
        let event = last(&records_of(&made.updater, &state.path()));
        assert_eq!(field(&event, "kind"), "pulled");
        assert_eq!(field(&event, "from"), "1.0.0");
    });
}

#[test]
fn records_a_failed_installs_rollback() {
    let tree = owner_tree("1.0.0");
    run(async move {
        let state = TempDir::new().unwrap();
        let made = shared_state(
            &tree,
            &state,
            Opts {
                fail_install: true,
                ..Opts::default()
            },
        );
        assert!(made.updater.perform_update().await.is_err());
        let event = last(&records_of(&made.updater, &state.path()));
        assert_eq!(field(&event, "kind"), "rolled-back");
        assert_eq!(field(&event, "from"), "2.0.0");
        assert_eq!(field(&event, "to"), "1.0.0");
    });
}

#[test]
fn holds_a_version_whose_health_check_failed_back_under_the_writable_state_root_and_records_the_rollback()
 {
    let tree = owner_tree("1.0.0");
    run(async move {
        let state = TempDir::new().unwrap();
        let made = shared_state(
            &tree,
            &state,
            Opts {
                unhealthy: true,
                ..Opts::default()
            },
        );
        let message = made.updater.perform_update().await.unwrap_err().to_string();
        assert!(message.contains("/health never answered"), "{message}");
        let records = records_of(&made.updater, &state.path());
        let hold = read_update_hold(&records).unwrap();
        assert_eq!(field(&hold, "target"), "2.0.0");
        assert_eq!(field(&hold, "step"), "the post-update health check");
        assert_eq!(field(&hold, "rollback"), "rolled-back");
        assert!(read_update_hold(&tree.install).is_none());
        assert_eq!(field(&last(&records), "kind"), "rolled-back");
    });
}

#[test]
fn gives_the_package_install_the_operators_auto_update_build_timeout_min_not_a_fixed_5_minutes() {
    let tree = owner_tree("1.0.0");
    run(async move {
        let made = make(
            &tree.install,
            Opts {
                build_timeout_min: Some(25.0),
                ..Opts::default()
            },
        );
        assert!(made.updater.perform_update().await.unwrap());
        assert_eq!(package_installs(&made)[0].timeout_ms, 25.0 * 60_000.0);
    });
}

#[test]
fn gives_the_rollbacks_reinstall_the_same_budget() {
    let tree = owner_tree("1.0.0");
    run(async move {
        let made = make(
            &tree.install,
            Opts {
                build_timeout_min: Some(25.0),
                fail_install: true,
                ..Opts::default()
            },
        );
        assert!(made.updater.perform_update().await.is_err());
        let calls = made.calls.borrow();
        let reinstall = calls.iter().find(|c| c.line() == "npm install").unwrap();
        assert_eq!(reinstall.timeout_ms, 25.0 * 60_000.0);
    });
}

#[test]
fn keeps_the_history_and_hold_of_installs_that_share_a_config_root_apart() {
    let failing = owner_tree("1.0.0");
    let healthy_tree = owner_tree("1.0.0");
    run(async move {
        let state = TempDir::new().unwrap();
        let a = shared_state(
            &failing,
            &state,
            Opts {
                unhealthy: true,
                ..Opts::default()
            },
        );
        let b = shared_state(&healthy_tree, &state, Opts::default());
        assert!(a.updater.perform_update().await.is_err());

        let result = b.updater.request_immediate_check().await.unwrap();
        assert!(result.available);
        assert_eq!(result.error, None);
        assert_eq!(result.held_back, None);
        assert!(read_update_history(&b.updater.get_update_records_root()).is_empty());
        let hold = read_update_hold(&a.updater.get_update_records_root()).unwrap();
        assert_eq!(field(&hold, "target"), "2.0.0");
        b.updater.shutdown();
    });
}
