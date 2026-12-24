//! `src/utils/process-runner-kill.test.ts`: the scripted system stands for the module mocks.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use common::{list, text};
use sb_js::json::{Value, parse};
use sb_proc::utils::process_runner::{TreeKillPlan, plan_tree_kill};

fn taskkill(command: &str, pid: &str) -> TreeKillPlan {
    TreeKillPlan::Taskkill {
        command: command.to_owned(),
        args: ["/pid", pid, "/T", "/F"].map(str::to_owned).to_vec(),
    }
}

#[test]
fn signals_the_whole_process_group_on_posix() {
    let group = |signal: &str| TreeKillPlan::Group {
        pid: -4321.0,
        signal: signal.to_owned(),
    };
    assert_eq!(
        plan_tree_kill("linux", 4321.0, "SIGTERM", &[]),
        group("SIGTERM")
    );
    assert_eq!(
        plan_tree_kill("darwin", 4321.0, "SIGKILL", &[]),
        group("SIGKILL")
    );
}

#[test]
fn walks_the_tree_with_taskkill_on_windows_by_absolute_path() {
    let env = [("SystemRoot".to_owned(), "C:\\Windows".to_owned())];
    assert_eq!(
        plan_tree_kill("win32", 4321.0, "SIGTERM", &env),
        taskkill("C:\\Windows\\System32\\taskkill.exe", "4321")
    );
}

#[test]
fn still_names_taskkill_when_systemroot_is_unknown() {
    assert_eq!(
        plan_tree_kill("win32", 7.0, "SIGKILL", &[]),
        taskkill("taskkill.exe", "7")
    );
}

/// The log of a scripted run.
fn run(scenario: &str) -> Vec<Value> {
    let scenario = parse(scenario).unwrap();
    let log = sb_rt::run(common::run_scripted(scenario)).unwrap();
    list(&log).to_vec()
}

fn entries<'a>(log: &'a [Value], kind: &str) -> Vec<&'a [Value]> {
    log.iter()
        .map(list)
        .filter(|entry| text(&entry[0]) == kind)
        .collect()
}

fn result<'a>(log: &'a [Value], key: &str) -> &'a Value {
    entries(log, "result")[0][1].get(key).unwrap()
}

#[test]
fn win32_spawns_without_a_process_group_and_kills_the_tree_with_taskkill() {
    let log = run(
        r#"{"fn":"run","platform":"win32","options":{"command":"cmd.exe",
        "args":["/d","/s","/c","ping"],"cwd":".","timeoutMs":20},
        "on":{"taskkill":[["close",1,null]]}}"#,
    );
    let options = &entries(&log, "spawn")[0][3];
    assert_eq!(options.get("detached"), Some(&Value::from(false)));
    assert_eq!(options.get("windowsHide"), Some(&Value::from(true)));
    let calls = entries(&log, "execFile");
    assert_eq!(calls.len(), 1);
    assert!(text(&calls[0][1]).to_lowercase().ends_with("taskkill.exe"));
    let args: Vec<String> = list(&calls[0][2]).iter().map(text).collect();
    assert_eq!(args, ["/pid", "4321", "/T", "/F"]);
    assert!(entries(&log, "kill").is_empty());
    assert_eq!(result(&log, "timedOut"), &Value::from(true));
}

#[test]
fn win32_falls_back_to_the_direct_child_when_taskkill_cannot_start() {
    let log = run(
        r#"{"fn":"run","platform":"win32","taskkill":"error","options":{"command":"cmd.exe",
        "args":[],"cwd":".","timeoutMs":20},
        "on":{"child.kill:SIGTERM":[["close",null,null]]}}"#,
    );
    assert_eq!(text(&entries(&log, "child.kill")[0][1]), "SIGTERM");
    assert_eq!(result(&log, "timedOut"), &Value::from(true));
    assert_eq!(result(&log, "exitCode"), &Value::from(124.0));
}

#[test]
fn posix_keeps_the_process_group_spawn_and_the_negative_pid_kill() {
    let log = run(
        r#"{"fn":"run","platform":"linux","options":{"command":"/bin/bash",
        "args":["-c","sleep 9"],"cwd":".","timeoutMs":20},
        "on":{"kill:SIGTERM":[["close",null,null]]}}"#,
    );
    assert_eq!(
        entries(&log, "spawn")[0][3].get("detached"),
        Some(&Value::from(true))
    );
    let kill = entries(&log, "kill")[0];
    assert_eq!(kill[1], Value::from(-4321.0));
    assert_eq!(text(&kill[2]), "SIGTERM");
    assert!(entries(&log, "execFile").is_empty());
    assert_eq!(result(&log, "timedOut"), &Value::from(true));
}
