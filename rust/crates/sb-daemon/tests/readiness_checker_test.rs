//! `src/daemon/deployment/readiness-checker.test.ts`.
#![allow(clippy::unwrap_used)]

mod deploy_common;

use std::rc::Rc;

use deploy_common::{FakeHost, Project, Script, config, exits, logs, says, world};
use sb_daemon::daemon::deployment::deployment_types::{DeploymentConfig, ReadinessResult};
use sb_daemon::daemon::deployment::readiness_checker::ReadinessChecker;
use sb_rt::sleep;

fn case(config: DeploymentConfig, scripts: Vec<Script>) -> (ReadinessChecker, Rc<FakeHost>) {
    let host = FakeHost::with(scripts);
    let checker = ReadinessChecker::new(config, "/project", logs(), host.clone(), Rc::default());
    (checker, host)
}

fn clean() -> [Script; 2] {
    [says("", "", 0), says("main", "", 0)]
}

fn passing() -> Vec<Script> {
    let [git, branch] = clean();
    vec![exits(0), git, branch]
}

async fn check(checker: &ReadinessChecker) -> ReadinessResult {
    checker.check_readiness(false).await.unwrap()
}

#[test]
fn returns_ready_true_when_test_passes_git_is_clean_and_branch_matches() {
    world(async {
        let (checker, host) = case(config(), passing());
        let result = check(&checker).await;
        assert!(result.ready && result.test_passed && result.git_clean && result.branch_match);
        assert!(!result.cached);
        assert_eq!(result.reason, None);
        let first = &host.spawned.borrow()[0];
        assert_eq!(first.file, "npm");
        assert_eq!(first.args, ["test"]);
        // Resolved: on Windows "/project" is on the current drive.
        let root = sb_js::path::resolve(&["/project"], || {
            std::env::current_dir()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        });
        assert_eq!(first.cwd.as_deref(), Some(root.as_str()));
    });
}

#[test]
fn returns_ready_false_when_test_command_fails() {
    world(async {
        let [git, branch] = clean();
        let (checker, _) = case(config(), vec![exits(1), git, branch]);
        let result = check(&checker).await;
        assert!(!result.ready && !result.test_passed);
        assert!(result.reason.unwrap().contains("test command failed"));
    });
}

#[test]
fn returns_ready_false_when_git_has_uncommitted_changes() {
    world(async {
        let dirty = vec![
            exits(0),
            says(" M src/file.ts\n", "", 0),
            says("main", "", 0),
        ];
        let (checker, _) = case(config(), dirty);
        let result = check(&checker).await;
        assert!(!result.ready && !result.git_clean);
        assert!(result.reason.unwrap().contains("uncommitted changes"));
    });
}

#[test]
fn returns_ready_false_when_branch_does_not_match_target() {
    world(async {
        let other = vec![exits(0), says("", "", 0), says("feature-branch", "", 0)];
        let (checker, _) = case(config(), other);
        let result = check(&checker).await;
        assert!(!result.ready && !result.branch_match);
        assert!(
            result
                .reason
                .unwrap()
                .contains("does not match target branch")
        );
    });
}

#[test]
fn is_not_ready_with_no_deployment_script_to_run() {
    world(async {
        let mut without = config();
        without.script_path = None;
        let (checker, _) = case(without, passing());
        let result = check(&checker).await;
        assert!(!result.ready);
        assert!(result.test_passed && result.git_clean && result.branch_match);
        assert!(result.reason.unwrap().contains("DEPLOY_SCRIPT_PATH"));
    });
}

#[test]
fn returns_ready_false_when_test_is_killed_by_signal() {
    world(async {
        let [git, branch] = clean();
        let killed = Script::Close {
            stdout: String::new(),
            stderr: String::new(),
            code: None,
            signal: Some("SIGTERM".to_owned()),
        };
        let (checker, _) = case(config(), vec![killed, git, branch]);
        let result = check(&checker).await;
        assert!(!result.ready && !result.test_passed);
    });
}

#[test]
fn returns_cached_result_on_second_call_without_force_refresh() {
    world(async {
        let (checker, host) = case(config(), passing());
        let first = check(&checker).await;
        assert!(!first.cached);
        let second = check(&checker).await;
        assert!(second.cached);
        assert_eq!(second.ready, first.ready);
        assert_eq!(host.spawned.borrow().len(), 3);
    });
}

#[test]
fn re_runs_check_on_force_refresh() {
    world(async {
        let mut twice = passing();
        twice.extend(passing());
        let (checker, host) = case(config(), twice);
        check(&checker).await;
        let second = checker.check_readiness(true).await.unwrap();
        assert!(!second.cached);
        assert_eq!(host.spawned.borrow().len(), 6);
    });
}

#[test]
fn skips_git_clean_check_when_require_clean_git_is_false() {
    world(async {
        let mut loose = config();
        loose.require_clean_git = false;
        let (checker, host) = case(loose, vec![exits(0), says("main", "", 0)]);
        let result = check(&checker).await;
        assert!(result.ready && result.git_clean);
        assert_eq!(host.spawned.borrow().len(), 2);
    });
}

#[test]
fn handles_spawn_error_gracefully() {
    world(async {
        let [git, branch] = clean();
        let failing = Script::Fail("spawn ENOENT".to_owned());
        let (checker, _) = case(config(), vec![failing, git, branch]);
        let result = check(&checker).await;
        assert!(!result.ready && !result.test_passed);
    });
}

#[test]
fn clears_the_sigkill_backstop_timer_when_the_child_errors() {
    world(async {
        let [git, branch] = clean();
        let mut with = config();
        with.test_command = "nonexistent-bin".to_owned();
        // The git children of the fake host report no exit, so their timeouts would fire too:
        // only the time of the test command's timers is passed.
        with.test_timeout_ms = 1_000.0;
        let failing = Script::Fail("spawn ENOENT".to_owned());
        let (checker, host) = case(with, vec![failing, git, branch]);
        let result = check(&checker).await;
        assert!(!result.test_passed);
        sleep(8_000.0).await;
        assert!(host.killed.borrow().is_empty());
    });
}

/// The original counts the chunks it decoded; that is inside `runBoundedProcess`
/// (`sb_proc`), so what is judged here is what the checker asks of it: the failure and a
/// message that holds 200 characters of a chatty command.
#[test]
fn caps_stderr_accumulation_on_a_chatty_failing_command() {
    world(async {
        let [git, branch] = clean();
        let mut with = config();
        with.test_command = "noisy-test".to_owned();
        let noisy = says("", &"x".repeat(200 * 2048), 1);
        let host = FakeHost::with(vec![noisy, git, branch]);
        let log = logs();
        let checker = ReadinessChecker::new(with, "/project", log.clone(), host, Rc::default());
        assert!(!check(&checker).await.test_passed);
        let message = format!("Test command failed with exit code 1: {}", "x".repeat(200));
        assert!(log.meta("warn", &message).is_some());
    });
}

#[test]
fn tokenizes_quoted_test_commands_without_invoking_a_shell() {
    world(async {
        let mut with = config();
        with.test_command = "npm run \"smoke suite\"".to_owned();
        let (checker, host) = case(with, passing());
        check(&checker).await;
        let first = &host.spawned.borrow()[0];
        assert_eq!(first.file, "npm");
        assert_eq!(first.args, ["run", "smoke suite"]);
    });
}

#[test]
fn fails_closed_when_the_test_command_has_unmatched_quotes() {
    world(async {
        let mut with = config();
        with.test_command = "npm run \"broken".to_owned();
        let [git, branch] = clean();
        let (checker, host) = case(with, vec![git, branch]);
        let result = check(&checker).await;
        assert!(!result.ready && !result.test_passed);
        assert_eq!(host.spawned.borrow().len(), 2);
    });
}

#[test]
fn combines_multiple_failure_reasons() {
    world(async {
        let all = vec![exits(1), says(" M file.ts", "", 0), says("develop", "", 0)];
        let (checker, _) = case(config(), all);
        let result = check(&checker).await;
        assert!(!result.ready);
        let reason = result.reason.unwrap();
        assert!(reason.contains("test command failed"));
        assert!(reason.contains("uncommitted changes"));
        assert!(reason.contains("does not match target branch"));
    });
}

#[test]
fn clears_cached_result_so_next_check_re_runs() {
    world(async {
        let mut twice = passing();
        twice.extend(passing());
        let (checker, host) = case(config(), twice);
        check(&checker).await;
        checker.invalidate_cache();
        assert!(!check(&checker).await.cached);
        assert_eq!(host.spawned.borrow().len(), 6);
    });
}

fn in_project(project: &Project) -> ReadinessChecker {
    ReadinessChecker::new(
        config(),
        &project.root(),
        logs(),
        FakeHost::with(vec![]),
        Rc::default(),
    )
}

#[test]
fn returns_resolved_path_for_valid_script_within_project_root() {
    let project = Project::new();
    let script = project.script("deploy.sh", "exit 0", true);
    let checker = in_project(&project);
    assert_eq!(
        checker.validate_script_path("scripts/deploy.sh").unwrap(),
        script
    );
}

#[test]
fn throws_on_path_traversal_attempt() {
    let checker = in_project(&Project::new());
    let error = checker
        .validate_script_path("../../etc/passwd")
        .unwrap_err();
    assert!(error.message.contains("Script path traversal detected"));
}

#[test]
fn throws_on_absolute_path_outside_project_root() {
    let checker = in_project(&Project::new());
    let error = checker.validate_script_path("/etc/passwd").unwrap_err();
    assert!(error.message.contains("Script path traversal detected"));
}

// Mode bits: on Windows `access(X_OK)` asks only whether the file is there
// (`validate_script_path_test::on_windows_a_script_without_the_execute_bit_is_accepted`).
#[cfg(unix)]
#[test]
fn throws_when_script_is_not_executable() {
    let project = Project::new();
    project.script("deploy.sh", "exit 0", false);
    let error = in_project(&project)
        .validate_script_path("scripts/deploy.sh")
        .unwrap_err();
    assert!(error.message.contains("Script not found or not executable"));
}
