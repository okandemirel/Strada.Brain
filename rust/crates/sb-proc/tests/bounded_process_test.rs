//! `src/daemon/deployment/bounded-process.test.ts`. `DeploymentExecutor` and `ReadinessChecker`
//! belong to a later unit: the first three cases make the call each of them makes and judge the
//! answer by its rule.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

#[cfg(unix)]
use std::cell::RefCell;
#[cfg(unix)]
use std::rc::Rc;
#[cfg(unix)]
use std::time::Instant;

use sb_proc::daemon::deployment::bounded_process::resolve_node_cli_command;
#[cfg(unix)]
use sb_proc::daemon::deployment::bounded_process::{
    BoundedProcessOptions, BoundedProcessResult, run_bounded_process,
};
#[cfg(unix)]
use sb_proc::host::Child;
#[cfg(unix)]
use sb_replay::TempDir;

#[cfg(unix)]
fn script(dir: &TempDir, name: &str, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let file = dir.join(name);
    std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    file
}

/// Alive and not a zombie (a killed orphan waits for init to reap it).
#[cfg(unix)]
fn running(pid: i32) -> bool {
    if std::path::Path::new("/proc").exists() {
        return std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|stat| !stat.contains(") Z "));
    }
    // SAFETY: signal 0 delivers nothing.
    #[allow(unsafe_code)]
    unsafe {
        libc::kill(pid, 0) == 0
    }
}

#[cfg(unix)]
fn stopped_within_2s(pid: i32) -> bool {
    let deadline = Instant::now() + std::time::Duration::from_secs(2);
    while Instant::now() < deadline && running(pid) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    !running(pid)
}

#[cfg(unix)]
fn background_pid(dir: &TempDir) -> i32 {
    std::fs::read_to_string(dir.join("bg.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

#[cfg(unix)]
fn stop(pid: i32) {
    // SAFETY: a signal to a process this test started.
    #[allow(unsafe_code)]
    unsafe {
        libc::kill(pid, libc::SIGKILL);
    }
}

#[cfg(unix)]
fn options(command: String, dir: &str, timeout_ms: f64) -> BoundedProcessOptions {
    BoundedProcessOptions {
        command,
        args: None,
        cwd: dir.to_owned(),
        env: None,
        timeout_ms,
        max_output_chars: 10.0 * 1024.0,
        kill_tree_on_exit: false,
        on_spawn: None,
    }
}

#[cfg(unix)]
fn run(options: BoundedProcessOptions) -> BoundedProcessResult {
    sb_rt::run(async move { run_bounded_process(options).await.unwrap() }).unwrap()
}

/// `DeploymentExecutor`'s `success`.
#[cfg(unix)]
fn succeeded(result: &BoundedProcessResult) -> bool {
    result.error.is_none()
        && !result.timed_out
        && result.exit_code == Some(0)
        && result.signal.is_none()
}

#[test]
#[cfg(unix)]
fn a_deploy_script_that_leaves_a_background_process_holding_stdout_still_completes() {
    let dir = TempDir::new().unwrap();
    let file = script(
        &dir,
        "deploy.sh",
        "sleep 30 &\necho $! > bg.pid\necho deployed\nexit 0",
    );
    let kept: Rc<RefCell<Option<Rc<dyn Child>>>> = Rc::default();
    let started = Instant::now();
    let mut o = options(file, &dir.path(), 20_000.0);
    let result = sb_rt::run(async move {
        let keep = kept.clone();
        o.on_spawn = Some(Box::new(move |child| {
            *keep.borrow_mut() = Some(child.clone());
            Ok(())
        }));
        run_bounded_process(o).await.unwrap()
    })
    .unwrap();

    let pid = background_pid(&dir);
    assert!(succeeded(&result));
    assert!(result.stdout.to_string_lossy().contains("deployed"));
    assert!(started.elapsed().as_millis() < 5000);
    // What a deploy script starts in the background may be the deployment itself.
    assert!(running(pid));
    stop(pid);
}

#[test]
#[cfg(unix)]
fn a_timed_out_deploy_script_is_terminated_together_with_its_process_tree() {
    let dir = TempDir::new().unwrap();
    let file = script(
        &dir,
        "deploy.sh",
        "sleep 30 &\necho $! > bg.pid\nsleep 30\necho never",
    );
    let started = Instant::now();
    // Time for the script to write the pid: macOS inspects a new script before its first run.
    let result = run(options(file, &dir.path(), 1500.0));

    assert!(!succeeded(&result));
    assert!(started.elapsed().as_millis() < 5000);
    assert!(stopped_within_2s(background_pid(&dir)));
}

#[test]
#[cfg(unix)]
fn a_readiness_test_command_that_leaves_a_watcher_behind_still_yields_a_verdict_and_the_watcher_is_stopped()
 {
    let dir = TempDir::new().unwrap();
    script(&dir, "run-tests.sh", "sleep 30 &\necho $! > bg.pid\nexit 0");
    let mut o = options("./run-tests.sh".to_owned(), &dir.path(), 20_000.0);
    o.args = Some(Vec::new());
    o.kill_tree_on_exit = true;
    let started = Instant::now();
    let result = run(o);

    // `ReadinessChecker`'s verdict.
    assert!(result.error.is_none() && !result.timed_out && result.signal.is_none());
    assert_eq!(result.exit_code, Some(0));
    assert!(started.elapsed().as_millis() < 5000);
    assert!(stopped_within_2s(background_pid(&dir)));
}

#[test]
#[cfg(unix)]
fn resolves_at_the_hard_deadline_and_reports_the_timeout() {
    let dir = TempDir::new().unwrap();
    let file = script(&dir, "hang.sh", "sleep 30\necho never");
    let mut o = options(file, &dir.path(), 200.0);
    o.max_output_chars = 1024.0;
    let result = run(o);
    assert!(result.timed_out);
    assert!(!(result.exit_code == Some(0) && result.signal.is_none()));
}

const EXEC_PATH: &str = "C:\\Program Files\\nodejs\\node.exe";
const NPM_CLI: &str = "C:\\Program Files\\nodejs\\node_modules\\npm\\bin\\npm-cli.js";
const NPX_CLI: &str = "C:\\Program Files\\nodejs\\node_modules\\npm\\bin\\npx-cli.js";

fn resolve(command: &str, args: &[&str], platform: &str, present: bool) -> (String, Vec<String>) {
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    resolve_node_cli_command(command, &args, platform, EXEC_PATH, |file| {
        present && (file == NPM_CLI || file == NPX_CLI)
    })
}

fn given(command: &str, args: &[&str]) -> (String, Vec<String>) {
    (
        command.to_owned(),
        args.iter().map(|a| (*a).to_owned()).collect(),
    )
}

#[test]
fn runs_a_bare_npm_or_npx_through_this_nodes_own_cli_script_on_windows() {
    assert_eq!(
        resolve("npm", &["test"], "win32", true),
        given(EXEC_PATH, &[NPM_CLI, "test"])
    );
    assert_eq!(
        resolve("NPM.cmd", &["run", "ci"], "win32", true),
        given(EXEC_PATH, &[NPM_CLI, "run", "ci"])
    );
    assert_eq!(
        resolve("npx", &["vitest"], "win32", true),
        given(EXEC_PATH, &[NPX_CLI, "vitest"])
    );
}

#[test]
fn leaves_every_other_command_and_every_other_platform_as_given() {
    assert_eq!(
        resolve("npm", &["test"], "linux", true),
        given("npm", &["test"])
    );
    assert_eq!(
        resolve("dotnet", &["test"], "win32", true),
        given("dotnet", &["test"])
    );
    assert_eq!(
        resolve("C:\\tools\\npm.cmd", &["test"], "win32", true),
        given("C:\\tools\\npm.cmd", &["test"])
    );
}

#[test]
fn falls_back_to_the_command_as_given_when_the_cli_script_is_not_beside_node() {
    assert_eq!(
        resolve("npm", &["test"], "win32", false),
        given("npm", &["test"])
    );
}
