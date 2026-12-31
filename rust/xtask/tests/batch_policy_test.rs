//! Port of src/tests/unit/vitest-batch-policy.test.ts.

#![allow(clippy::unwrap_used)]

mod common;

use sb_js::json;
use xtask::batch_policy::{
    Failed, Log, MAX_LISTED_FAILURES, Outcome, failures_from_json_report, format_failures,
    run_all_batches,
};

#[derive(Default)]
struct Recorder {
    out: Vec<String>,
    err: Vec<String>,
}

impl Log for Recorder {
    fn log(&mut self, line: &str) {
        self.out.push(line.to_owned());
    }
    fn error(&mut self, line: &str) {
        self.err.push(line.to_owned());
    }
}

fn batches(files: &[&[&str]]) -> Vec<Vec<String>> {
    files
        .iter()
        .map(|b| b.iter().map(|f| (*f).to_owned()).collect())
        .collect()
}

#[test]
fn runs_every_batch_after_a_failure_and_exits_with_the_first_failing_code() {
    let all = batches(&[
        &["a.test.ts"],
        &["b.test.ts", "c.test.ts"],
        &["d.test.ts"],
        &["e.test.ts"],
    ]);
    let mut ran = Vec::new();
    let mut log = Recorder::default();
    let exit = run_all_batches(
        &all,
        |batch| {
            ran.push(batch.to_vec());
            Ok(Outcome::from(match batch[0].as_str() {
                "b.test.ts" => 1,
                "d.test.ts" => 2,
                _ => 0,
            }))
        },
        &mut log,
    );
    assert_eq!(ran, all);
    assert_eq!(exit, 1);
    let summary = log.err.join("\n");
    assert!(summary.contains("2 of 4 batches FAILED"));
    assert!(summary.contains("batch 2/4 (2 files) exited 1"));
    assert!(summary.contains("batch 3/4 (1 files) exited 2"));
    assert!(!summary.contains("batch 1/4"));
    assert!(!summary.contains("batch 4/4"));
}

#[test]
fn exits_0_and_says_so_when_every_batch_passes() {
    let mut log = Recorder::default();
    let all = batches(&[&["a.test.ts"], &["b.test.ts"]]);
    assert_eq!(run_all_batches(&all, |_| Ok(Outcome::from(0)), &mut log), 0);
    assert!(log.out.last().unwrap().contains("all 2 batches passed"));
    assert!(log.err.is_empty());
}

#[test]
fn a_batch_killed_by_a_signal_is_a_failure_and_the_batches_after_it_still_run() {
    let mut ran = Vec::new();
    let mut log = Recorder::default();
    let exit = run_all_batches(
        &batches(&[&["a.test.ts"], &["b.test.ts"]]),
        |batch| {
            ran.push(batch[0].clone());
            if batch[0] == "a.test.ts" {
                return Err("vitest exited via signal SIGKILL".to_owned());
            }
            Ok(Outcome::from(0))
        },
        &mut log,
    );
    assert_eq!(ran, ["a.test.ts", "b.test.ts"]);
    assert_eq!(exit, 1);
    assert!(
        log.err
            .join("\n")
            .contains("batch 1/2 (1 files) exited 1 (vitest exited via signal SIGKILL)")
    );
}

fn failed(file: &str, test: Option<&str>, message: &str) -> Failed {
    Failed {
        file: file.to_owned(),
        test: test.map(str::to_owned),
        message: message.to_owned(),
    }
}

#[test]
fn lists_every_failing_test_of_every_batch_at_the_end_grouped_by_file() {
    let mut log = Recorder::default();
    let exit = run_all_batches(
        &batches(&[&["a.test.ts"], &["b.test.ts"], &["c.test.ts"]]),
        |batch| {
            let failures = match batch[0].as_str() {
                "a.test.ts" => vec![failed(
                    "src/a.test.ts",
                    Some("a > works"),
                    "AssertionError: expected 1 to be 2\n    at a.test.ts:3",
                )],
                "c.test.ts" => vec![failed(
                    "src/c.test.ts",
                    None,
                    "\nError: Cannot find module 'x'",
                )],
                _ => return Ok(Outcome::from(0)),
            };
            Ok(Outcome {
                exit_code: 1,
                failures,
            })
        },
        &mut log,
    );
    assert_eq!(exit, 1);
    let summary = log.err.join("\n");
    assert!(summary.contains("2 failing test(s) in 2 file(s)"));
    assert!(
        summary.contains("  src/a.test.ts\n    - a > works: AssertionError: expected 1 to be 2")
    );
    assert!(!summary.contains("at a.test.ts:3"));
    assert!(
        summary
            .contains("  src/c.test.ts\n    - (file failed to run): Error: Cannot find module 'x'")
    );
    assert!(!summary.contains("marked FAIL in its batch's output above"));
}

#[test]
fn caps_the_list_and_says_how_many_it_left_out() {
    let many: Vec<Failed> = (0..MAX_LISTED_FAILURES + 5)
        .map(|i| failed("src/x.test.ts", Some(&format!("t{i}")), "m"))
        .collect();
    let lines = format_failures(&many);
    assert_eq!(
        lines.iter().filter(|l| l.starts_with("    - ")).count(),
        MAX_LISTED_FAILURES
    );
    assert!(lines.last().unwrap().contains("and 5 more"));
}

#[test]
fn reads_failures_from_a_vitest_json_report_with_platform_neutral_paths() {
    let report = json::parse(
        r#"{"testResults":[
        {"name":"D:\\repo\\src\\a.test.ts","status":"failed","message":"","assertionResults":[
          {"fullName":"a > ok","status":"passed","failureMessages":[]},
          {"fullName":"a > bad","status":"failed","failureMessages":["Error: bad\n at x"]}]},
        {"name":"D:\\repo\\src\\b.test.ts","status":"failed","message":"SyntaxError: nope","assertionResults":[]},
        {"name":"D:\\repo\\src\\c.test.ts","status":"passed","message":"","assertionResults":[]}]}"#,
    )
    .unwrap();
    let failures = failures_from_json_report(&report, |f| f.replace("D:\\repo\\", ""));
    assert_eq!(
        failures,
        [
            failed("src/a.test.ts", Some("a > bad"), "Error: bad\n at x"),
            failed("src/b.test.ts", None, "SyntaxError: nope"),
        ]
    );
    assert!(failures_from_json_report(&sb_js::json::Value::Null, str::to_owned).is_empty());
}

#[cfg(unix)]
#[test]
fn the_runner_delegates_to_the_policy_and_keeps_forwarded_arguments_as_a_single_run() {
    let world = common::World::new();
    common::fake(&world, "node", r#"case "$*" in *red*) exit 3;; esac"#);
    for i in 0..45 {
        world.write(&format!("src/t{i:02}.test.ts"), "");
    }
    world.write("src/red.test.ts", "");
    // Every batch runs, the policy says which failed, and its first code is the command's.
    let said = world.run(&["test-batches"]);
    assert_eq!(said.status, 3, "{}", said.stderr);
    assert!(said.stdout.contains("[vitest-batch] 2/2 (23 files)"));
    assert!(said.stderr.contains("1 of 2 batches FAILED"));
    assert_eq!(world.calls().lines().count(), 2);
    // `test -- <files>` is still one vitest run with the caller's arguments.
    let said = world.run(&["test-batches", "src/red", "-t", "x"]);
    assert_eq!(said.status, 3);
    assert_eq!(said.stdout, "");
    let calls = world.calls();
    assert_eq!(calls.lines().count(), 1);
    assert!(
        calls.ends_with("run --disableConsoleIntercept src/red -t x\n"),
        "{calls}"
    );
}
