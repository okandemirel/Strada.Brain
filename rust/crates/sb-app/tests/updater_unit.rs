//! `tests/unit/auto-updater.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod updater_common;

use std::rc::Rc;

use sb_app::core::auto_updater::{
    AutoUpdater, InstallMethod, RuntimeProcessInfo, UpdateError, parse_lsof_cwd,
    parse_ps_runtime_processes, parse_windows_runtime_processes,
};
use sb_js::path;
use sb_replay::TempDir;
use sb_rt::{Task, use_virtual_time};
use updater_common::*;

/// An install root and a state root (the original's `STRADA_HOME`).
struct Folders {
    dir: TempDir,
    state: TempDir,
}

fn folders() -> Folders {
    Folders {
        dir: TempDir::new().unwrap(),
        state: TempDir::new().unwrap(),
    }
}

fn checkout() -> Folders {
    let folders = folders();
    mkdir(&folders.dir.join(".git"));
    folders
}

/// `mockConfig`: notices and the restart on.
fn rig(folders: &Folders) -> Rig {
    let mut rig = Rig::new(&folders.dir.path(), &folders.state.path());
    rig.config.auto_restart = true;
    rig
}

fn answering(
    folders: &Folders,
    calls: &Calls,
    answer: impl Fn(&Call) -> Task<Result<String, UpdateError>> + 'static,
) -> Rig {
    let mut rig = rig(folders);
    rig.options.command_runner = Some(runner(calls, answer));
    rig.options.source_launcher_refresher = Some(healthy());
    rig
}

fn upstream_query(call: &Call) -> bool {
    call.cmd == "git"
        && call
            .args
            .starts_with(&["rev-parse".to_owned(), "--abbrev-ref".to_owned()])
}

fn rev_parse(call: &Call) -> bool {
    call.cmd == "git" && call.args[0] == "rev-parse"
}

/// A checkout whose upstream is `upstream` and whose every revision is `abc123`.
fn tracking(upstream: &'static str) -> impl Fn(&Call) -> Task<Result<String, UpdateError>> {
    move |call| {
        if upstream_query(call) {
            ok(upstream)
        } else if rev_parse(call) {
            ok("abc123\n")
        } else {
            ok("")
        }
    }
}

fn detects(dir: &TempDir, install: &str, global: Option<String>) -> InstallMethod {
    let mut rig = Rig::new(install, &dir.path());
    if let Some(global) = global {
        rig.options.global_npm_root_resolver = Some(Rc::new(move || Some(global.clone())));
    }
    rig.build().detect_install_method()
}

#[test]
fn should_detect_git_when_git_directory_exists() {
    let folders = checkout();
    assert_eq!(
        detects(&folders.dir, &folders.dir.path(), None),
        InstallMethod::Git
    );
}

#[test]
fn should_detect_npm_local_when_install_root_is_outside_the_global_npm_root() {
    let dir = TempDir::new().unwrap();
    let global = dir.join("global-node-modules");
    assert_eq!(
        detects(&dir, &dir.path(), Some(global)),
        InstallMethod::NpmLocal
    );
}

#[test]
fn should_detect_npm_global_when_install_root_lives_under_the_global_npm_root() {
    let dir = TempDir::new().unwrap();
    let global = dir.join("global-node-modules");
    let install = path::join(&[&global, "strada-brain"]);
    mkdir(&install);
    assert_eq!(
        detects(&dir, &install, Some(global)),
        InstallMethod::NpmGlobal
    );
}

#[test]
fn should_parse_semver_from_npm_view_output() {
    let parse = AutoUpdater::parse_version_from_output;
    assert_eq!(parse("1.2.3\n").as_deref(), Some("1.2.3"));
    assert_eq!(parse("  0.2.0 \n").as_deref(), Some("0.2.0"));
}

#[test]
fn should_return_null_for_invalid_output() {
    assert_eq!(AutoUpdater::parse_version_from_output("npm ERR!"), None);
    assert_eq!(AutoUpdater::parse_version_from_output(""), None);
}

#[test]
fn parses_strada_runtime_candidates_from_ps_output() {
    let commands = [
        (
            101.0,
            "/opt/homebrew/bin/node --import tsx /tmp/Strada.Brain/src/index.ts start",
        ),
        (
            202.0,
            "/opt/homebrew/bin/node /tmp/Strada.Brain/dist/index.js start --channel web",
        ),
        (
            250.0,
            "/opt/homebrew/bin/node --import tsx /tmp/Strada.Brain/src/index.ts cli",
        ),
        (
            303.0,
            "/opt/homebrew/bin/node /tmp/other-app/src/index.ts start",
        ),
        (
            404.0,
            "/opt/homebrew/bin/node --import tsx /tmp/Strada.Brain/src/index.ts supervise --channel web",
        ),
    ];
    let listing: Vec<String> = commands
        .iter()
        .map(|(pid, command)| format!("{pid} {command}"))
        .collect();

    let found: Vec<(f64, String)> = parse_ps_runtime_processes(&listing.join("\n"))
        .into_iter()
        .map(|p| (p.pid, p.command))
        .collect();

    assert_eq!(
        found,
        commands.map(|(pid, command)| (pid, command.to_owned()))
    );
}

#[test]
fn parses_cwd_from_lsof_output() {
    assert_eq!(
        parse_lsof_cwd("p1234\nfcwd\nn/Users/test/Strada.Brain\n").as_deref(),
        Some("/Users/test/Strada.Brain")
    );
    assert_eq!(parse_lsof_cwd("p1234\nfcwd\n"), None);
}

#[test]
fn should_parse_windows_powershell_json_output() {
    let output = r#"[
        {"pid":1234,"command":"node C:\\Users\\test\\Strada.Brain\\src\\index.ts start"},
        {"pid":5678,"command":"node C:\\Users\\test\\Strada.Brain\\dist\\index.js supervise"},
        {"pid":9999,"command":"node C:\\Users\\test\\other-app\\src\\index.ts start"}
    ]"#;
    // All 3 match the regex; filtering by install root happens later.
    let pids: Vec<f64> = parse_windows_runtime_processes(output)
        .iter()
        .map(|p| p.pid)
        .collect();
    assert_eq!(pids, [1234.0, 5678.0, 9999.0]);
}

#[test]
fn should_handle_single_process_output() {
    let candidates =
        parse_windows_runtime_processes(r#"{"pid":1234,"command":"node src\\index.ts start"}"#);
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].pid, 1234.0);
}

#[test]
fn should_handle_invalid_json_gracefully() {
    assert!(parse_windows_runtime_processes("not json").is_empty());
}

#[test]
fn should_correctly_compare_semver_versions() {
    let newer = AutoUpdater::is_newer_version;
    assert!(newer("0.1.0", "0.2.0"));
    assert!(!newer("0.2.0", "0.1.0"));
    assert!(!newer("0.1.0", "0.1.0"));
    assert!(newer("1.0.0", "2.0.0"));
    assert!(newer("0.1.0", "0.1.1"));
}

/// Whether an updater takes the lock over one that holds `held`, released again when it does.
fn takes_over(held: Option<String>, check: impl FnOnce(bool, &str) + 'static) {
    let folders = folders();
    run(async move {
        let lock = folders.dir.join(".strada-update.lock");
        if let Some(held) = held {
            write(&lock, &held);
        }
        let updater = rig(&folders).build();
        let taken = updater.acquire_lock().unwrap();
        check(taken, &lock);
        if taken {
            updater.release_lock();
            assert!(!exists(&lock));
        }
    });
}

#[test]
fn should_acquire_and_release_lock() {
    takes_over(None, |taken, lock| {
        assert!(taken);
        let content = sb_js::json::parse(&read(lock)).unwrap();
        assert_eq!(field(&content, "pid"), std::process::id().to_string());
        assert!(content.get("timestamp").is_some());
    });
}

fn own_lock(age_ms: f64, start_age_ms: Option<f64>) -> String {
    let now = now();
    let start =
        start_age_ms.map_or_else(String::new, |age| format!(r#","startTime":{}"#, now - age));
    format!(
        r#"{{"pid":{},"timestamp":{}{start}}}"#,
        std::process::id(),
        now - age_ms
    )
}

#[test]
fn should_not_acquire_lock_when_held_by_live_process() {
    takes_over(Some(own_lock(0.0, None)), |taken, _| assert!(!taken));
}

#[test]
fn should_detect_stale_lock_from_dead_process() {
    let held = format!(r#"{{"pid":999999999,"timestamp":{}}}"#, now());
    takes_over(Some(held), |taken, _| assert!(taken));
}

#[test]
fn should_detect_stale_lock_older_than_the_longest_update_can_run() {
    takes_over(Some(own_lock(3.0 * 3_600_000.0, None)), |taken, _| {
        assert!(taken);
    });
}

#[test]
fn should_detect_pid_reuse_and_remove_stale_lock() {
    takes_over(Some(own_lock(0.0, Some(3_600_000.0))), |taken, _| {
        assert!(taken);
    });
}

#[test]
fn should_shutdown_cleanly_without_errors() {
    let folders = folders();
    run(async move {
        rig(&folders).build().shutdown();
    });
}

#[test]
fn should_persist_pending_version_across_restarts() {
    let folders = folders();
    mkdir(&folders.dir.join(".strada"));
    run(async move {
        let first = rig(&folders).build();
        first.set_pending_version("1.2.3");
        first.shutdown();

        let pending = folders.dir.join(".strada/pending-update");
        assert_eq!(read(&pending), "1.2.3");

        let second = rig(&folders).build();
        second.init().await.unwrap();
        assert_eq!(
            second
                .pending_version()
                .as_str()
                .map(|v| v.to_string_lossy()),
            Some("1.2.3".to_owned())
        );
        second.shutdown();
    });
}

#[test]
fn should_clear_pending_version_file_after_successful_update() {
    let folders = folders();
    let pending = folders.dir.join(".strada/pending-update");
    write(&pending, "1.2.3");
    run(async move {
        let updater = rig(&folders).build();
        updater.init().await.unwrap();
        updater.test_clear_pending_version();
        assert!(!exists(&pending));
    });
}

#[test]
fn surfaces_git_update_check_failures_instead_of_pretending_the_install_is_current() {
    let folders = checkout();
    run(async move {
        let rig = answering(&folders, &Calls::default(), |call| {
            if call.cmd == "git" && call.args[0] == "fetch" {
                fail("fetch failed")
            } else {
                ok("")
            }
        });
        let result = rig.build().check_for_update().await;
        assert!(!result.available);
        assert_eq!(result.latest_version, None);
        assert_eq!(result.error.as_deref(), Some("fetch failed"));
    });
}

const UPDATE_COMMANDS: [&str; 5] = [
    "git rev-parse --abbrev-ref --symbolic-full-name @{upstream}",
    "git status --porcelain",
    "git rev-parse HEAD",
    "git pull --no-rebase origin main",
    // The rollback guard reads where the pull actually left HEAD.
    "git rev-parse HEAD",
];

#[test]
fn refreshes_installed_launcher_bindings_after_a_successful_git_update() {
    let folders = checkout();
    run(async move {
        let calls = Calls::default();
        let refreshed = Calls::default();
        let mut rig = answering(&folders, &calls, tracking("origin/main\n"));
        let count = refreshed.clone();
        rig.options.source_launcher_refresher = Some(Rc::new(move || {
            count.borrow_mut().push(Call {
                cmd: String::new(),
                args: Vec::new(),
                timeout_ms: 0.0,
                cwd: None,
            });
            ready(Ok(()))
        }));

        assert!(rig.build().perform_update().await.unwrap());
        let mut expected = UPDATE_COMMANDS.to_vec();
        expected.extend(["npm install", "npm run build"]);
        assert_eq!(lines(&calls), expected);
        assert_eq!(refreshed.borrow().len(), 1);
    });
}

#[test]
fn uses_dynamically_resolved_upstream_remote_and_branch() {
    let folders = checkout();
    run(async move {
        let calls = Calls::default();
        let rig = answering(&folders, &calls, tracking("upstream/develop\n"));
        assert!(rig.build().perform_update().await.unwrap());
        assert!(lines(&calls).contains(&"git pull --no-rebase upstream develop".to_owned()));
    });
}

#[test]
fn falls_back_to_origin_main_when_upstream_detection_fails() {
    let folders = checkout();
    run(async move {
        let calls = Calls::default();
        let rig = answering(&folders, &calls, |call| {
            if upstream_query(call) {
                fail("no upstream")
            } else if rev_parse(call) {
                ok("abc123\n")
            } else {
                ok("")
            }
        });
        assert!(rig.build().perform_update().await.unwrap());
        assert!(lines(&calls).contains(&"git pull --no-rebase origin main".to_owned()));
        assert!(rig.said().contains("falling back to origin/main"));
    });
}

#[test]
fn keeps_the_update_successful_when_launcher_refresh_fails() {
    let folders = checkout();
    run(async move {
        let mut rig = answering(&folders, &Calls::default(), tracking("origin/main\n"));
        rig.options.source_launcher_refresher = Some(unhealthy("wrapper rewrite failed"));
        assert!(rig.build().perform_update().await.unwrap());
        assert!(rig.said().contains("launcher bindings were not refreshed"));
    });
}

fn portal_checkout() -> Folders {
    let folders = checkout();
    write(&folders.dir.join("web-portal/package.json"), "{}");
    folders
}

#[test]
fn installs_web_portal_dependencies_when_web_portal_package_json_exists() {
    let folders = portal_checkout();
    run(async move {
        let calls = Calls::default();
        let rig = answering(&folders, &calls, tracking("origin/main\n"));
        assert!(rig.build().perform_update().await.unwrap());
        let mut expected = UPDATE_COMMANDS.to_vec();
        expected.extend(["npm install", "npm install", "npm run build"]);
        assert_eq!(lines(&calls), expected);
        assert_eq!(
            cwds_of(&calls.borrow(), "npm install"),
            [
                folders.dir.path(),
                path::join(&[&folders.dir.path(), "web-portal"])
            ]
        );
    });
}

fn portal_installs(calls: &Calls, folders: &Folders) -> usize {
    let portal = path::join(&[&folders.dir.path(), "web-portal"]);
    cwds_of(&calls.borrow(), "npm install")
        .iter()
        .filter(|cwd| **cwd == portal)
        .count()
}

#[test]
fn restores_web_portal_dependencies_when_rollback_follows_a_build_failure() {
    let folders = portal_checkout();
    run(async move {
        let calls = Calls::default();
        let rig = answering(&folders, &calls, |call| {
            if call.cmd == "git" && call.args[0] == "status" {
                ok("")
            } else if rev_parse(call) {
                ok("abc123\n")
            } else if call.line() == "npm run build" {
                fail("build failed")
            } else {
                ok(call.cwd.clone().unwrap_or_default())
            }
        });
        let message = rig.build().perform_update().await.unwrap_err().to_string();
        assert!(message.contains("build failed"), "{message}");
        assert_eq!(portal_installs(&calls, &folders), 2);
    });
}

#[test]
fn runs_health_check_after_successful_git_update_and_rolls_back_on_failure() {
    let folders = portal_checkout();
    run(async move {
        let calls = Calls::default();
        let checks = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut rig = answering(&folders, &calls, tracking("origin/main\n"));
        let count = checks.clone();
        rig.options.health_checker = Some(Rc::new(move || {
            count.set(count.get() + 1);
            ready(Err(UpdateError::new("health check failed")))
        }));

        let message = rig.build().perform_update().await.unwrap_err().to_string();
        assert!(message.contains("health check failed"), "{message}");
        assert_eq!(checks.get(), 1);
        assert!(rig.said().contains("health check failed"));
        assert!(lines(&calls).contains(&"git reset --hard abc123".to_owned()));
        assert_eq!(portal_installs(&calls, &folders), 2);
    });
}

#[test]
fn skips_health_check_when_healthchecker_is_not_provided_and_dist_index_js_is_absent() {
    let folders = checkout();
    run(async move {
        let calls = Calls::default();
        let rig = answering(&folders, &calls, tracking("origin/main\n"));
        assert!(rig.build().perform_update().await.unwrap());
        assert!(!lines(&calls).iter().any(|c| c.contains("--version")));
    });
}

fn package(dir: &TempDir) {
    write(
        &dir.join("package.json"),
        r#"{"name":"strada-brain","version":"1.0.0"}"#,
    );
}

/// An updater of the package at `dir` that finds these runtimes, each with its folder.
fn inspecting(folders: &Folders, runtimes: &[(f64, &str)]) -> AutoUpdater {
    let found: Vec<RuntimeProcessInfo> = runtimes
        .iter()
        .map(|(pid, cwd)| RuntimeProcessInfo {
            pid: *pid,
            cwd: Some((*cwd).to_owned()),
            command: "node src/index.ts start".to_owned(),
        })
        .collect();
    let mut rig = rig(folders);
    rig.options.runtime_inspector = Some(Rc::new(move || ready(Ok(found.clone()))));
    rig.build()
}

async fn notice(updater: &AutoUpdater) -> Option<String> {
    updater
        .get_post_update_notice()
        .await
        .unwrap()
        .map(|n| n.to_string_lossy())
}

#[test]
fn reports_when_the_currently_updated_checkout_still_has_a_running_runtime() {
    let folders = folders();
    package(&folders.dir);
    run(async move {
        let dir = folders.dir.path();
        let updater = inspecting(&folders, &[(4242.0, &dir)]);
        assert!(notice(&updater).await.unwrap().contains("still running"));
        let inspection = updater.inspect_local_runtimes().await.unwrap();
        assert_eq!(inspection.matching_runtime.map(|r| r.pid), Some(4242.0));
    });
}

#[test]
fn reports_both_the_matching_and_foreign_runtimes_when_both_are_active() {
    let folders = folders();
    let other = TempDir::new().unwrap();
    package(&folders.dir);
    package(&other);
    run(async move {
        let (dir, other) = (folders.dir.path(), other.path());
        let updater = inspecting(&folders, &[(4242.0, &dir), (5252.0, &other)]);
        assert!(notice(&updater).await.unwrap().contains("still running"));
        assert!(notice(&updater).await.unwrap().contains(&other));
    });
}

#[test]
fn reports_when_a_different_checkout_owns_the_active_runtime() {
    let folders = folders();
    let other = TempDir::new().unwrap();
    package(&folders.dir);
    package(&other);
    run(async move {
        let other = other.path();
        let updater = inspecting(&folders, &[(5252.0, &other)]);
        assert!(notice(&updater).await.unwrap().contains(&other));
        let inspection = updater.inspect_local_runtimes().await.unwrap();
        assert!(inspection.matching_runtime.is_none());
        assert_eq!(inspection.runtimes.len(), 1);
    });
}

#[test]
fn returns_no_notice_when_no_active_runtime_is_detected() {
    let folders = folders();
    package(&folders.dir);
    run(async move {
        let updater = inspecting(&folders, &[]);
        assert_eq!(notice(&updater).await, None);
    });
}

#[test]
fn notifies_to_restart_manually_when_not_under_daemon() {
    let folders = checkout();
    run(async move {
        let mut rig = rig(&folders);
        rig.options.command_runner = Some(silent());
        rig.options.is_daemon_process = Some(Rc::new(|| false));
        let updater = rig.build();
        updater.set_pending_version("1.2.3");
        // The original, too, only checks that nothing ended the process.
        assert_eq!(rig.kills.get(), 0);
        updater.shutdown();
    });
}

#[test]
fn uses_configurable_restart_delay_when_autorestartdelayms_is_set() {
    let folders = checkout();
    run(async move {
        use_virtual_time();
        let mut rig = rig(&folders);
        rig.config.auto_restart_delay_ms = Some(5000.0);
        rig.options.command_runner = Some(silent());
        rig.options.is_daemon_process = Some(Rc::new(|| true));
        let updater = rig.build();
        updater.set_pending_version("1.2.3");

        updater.test_start_idle_monitoring();
        advance(30_000).await;
        assert_eq!(rig.kills.get(), 0);

        advance(5_000).await;
        assert_eq!(rig.kills.get(), 1);
        updater.shutdown();
    });
}

fn npm_folders() -> Folders {
    let folders = folders();
    package(&folders.dir);
    write(
        &folders.dir.join("package-lock.json"),
        r#"{"lockfileVersion": 3}"#,
    );
    write(
        &folders.dir.join("node_modules/strada-brain/index.js"),
        "old",
    );
    folders
}

fn npm_rig(folders: &Folders, fails: bool) -> Rig {
    let mut rig = rig(folders);
    rig.options.command_runner = Some(runner(&Calls::default(), move |call| {
        if fails
            && call.cmd == "npm"
            && call.args[0] == "install"
            && call
                .args
                .get(1)
                .is_some_and(|a| a.starts_with("strada-brain@"))
        {
            fail("npm install failed")
        } else {
            ok("")
        }
    }));
    let global = folders.dir.join("global");
    rig.options.global_npm_root_resolver = Some(Rc::new(move || Some(global.clone())));
    rig
}

#[test]
fn rolls_back_npm_local_install_on_failure_and_restores_package_files() {
    let folders = npm_folders();
    let manifest = folders.dir.join("package.json");
    let before = read(&manifest);
    run(async move {
        let rig = npm_rig(&folders, true);
        let message = rig.build().perform_update().await.unwrap_err().to_string();
        assert!(
            message.contains("npm install failed for strada-brain@latest"),
            "{message}"
        );
        assert_eq!(read(&manifest), before);
        assert_eq!(
            read(&folders.dir.join("node_modules/strada-brain/index.js")),
            "old"
        );
        assert!(!exists(
            &folders.dir.join(".strada-update-backup-package.json")
        ));
    });
}

#[test]
fn performs_health_check_after_npm_update_and_rolls_back_on_failure() {
    let folders = npm_folders();
    run(async move {
        let mut rig = npm_rig(&folders, false);
        rig.options.health_checker = Some(unhealthy("health check failed"));
        let message = rig.build().perform_update().await.unwrap_err().to_string();
        assert!(message.contains("health check failed"), "{message}");
        assert!(rig.said().contains("health check failed"));
    });
}

/// A git whose checkout is at `aaa` and whose origin is at `remote`, `behind` commits ahead.
fn behind(
    remote: &'static str,
    behind: &'static str,
) -> impl Fn(&Call) -> Task<Result<String, UpdateError>> {
    move |call| match call.line().as_str() {
        "git rev-parse HEAD" => ok("aaa\n"),
        "git rev-parse origin/main" => ok(remote),
        line if line.starts_with("git rev-list") => ok(behind),
        _ => ok(""),
    }
}

#[test]
fn triggers_idle_monitoring_when_update_is_available() {
    let folders = checkout();
    run(async move {
        let mut rig = rig(&folders);
        rig.options.command_runner = Some(runner(&Calls::default(), behind("bbb\n", "3\n")));
        let updater = rig.build();

        let result = updater.request_immediate_check().await.unwrap();
        assert!(result.available);
        assert_eq!(result.error, None);
        assert!(rig.said().contains("triggered by webhook"));
        updater.shutdown();
    });
}

#[test]
fn does_not_start_idle_monitoring_when_already_up_to_date() {
    let folders = checkout();
    run(async move {
        let mut rig = rig(&folders);
        rig.options.command_runner = Some(runner(&Calls::default(), behind("aaa\n", "0\n")));
        let updater = rig.build();

        let result = updater.request_immediate_check().await.unwrap();
        assert!(!result.available);
        assert_eq!(result.error, None);
        assert!(rig.notices.borrow().is_empty());
        updater.shutdown();
    });
}

#[test]
fn keeps_a_pending_update_alive_when_idle_auto_update_hits_lock_contention() {
    let folders = checkout();
    run(async move {
        use_virtual_time();
        let mut rig = rig(&folders);
        rig.options.command_runner = Some(runner(&Calls::default(), behind("bbb\n", "3\n")));
        let updater = rig.build();
        // In place of the original's stubbed `performUpdate`: a live lock, so it returns false.
        write(
            &folders.dir.join(".strada-update.lock"),
            &own_lock(0.0, None),
        );

        updater.request_immediate_check().await.unwrap();
        advance(30_000).await;

        assert!(updater.was_locked_out());
        assert_eq!(
            updater
                .pending_version()
                .as_str()
                .map(|v| v.to_string_lossy()),
            Some("bbb".to_owned())
        );
        assert!(updater.is_idle_monitoring());
        updater.shutdown();
    });
}
