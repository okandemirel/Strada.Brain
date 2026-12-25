//! Counterparts of `src/tasks/test-verdict.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_records::tasks::test_verdict::{TestEvidence, derive_test_verdict, find_test_run_lines};

fn seen(tool: Option<&str>, content: &str, is_error: Option<bool>) -> TestEvidence {
    TestEvidence {
        content: content.into(),
        is_error,
        tool_name: tool.map(str::to_owned),
    }
}

/// A `unity_test_run` result with no error flag.
fn run(content: &str) -> TestEvidence {
    seen(Some("unity_test_run"), content, None)
}

fn derive(evidence: &[TestEvidence]) -> TaskTestVerdict {
    derive_test_verdict(evidence).unwrap()
}

fn detail(v: &TaskTestVerdict) -> String {
    v.detail.to_string_lossy()
}

fn run_lines(text: &str) -> Vec<String> {
    find_test_run_lines(&text.into())
        .unwrap()
        .iter()
        .map(|l| l.to_string_lossy())
        .collect()
}

#[test]
fn the_output_of_a_tool_that_cannot_run_tests_is_not_a_test_run() {
    let v = derive(&[
        seen(
            Some("file_read"),
            "All 0 tests passed (not unfiltered)",
            None,
        ),
        seen(
            None,
            "PlayMode verification passed: 12 of 12 tests passed (unfiltered — the whole PlayMode suite)",
            None,
        ),
    ]);
    assert_eq!(v.tests_green, None);
    let real = derive(&[seen(
        Some("unity_verify_change"),
        "PlayMode verification passed: 12 of 12 tests passed (unfiltered — the whole PlayMode suite)",
        None,
    )]);
    assert_eq!(real.tests_green, Some(true));
}

#[test]
fn no_test_run_evidence_gives_an_undefined_verdict() {
    let v = derive(&[
        run("compile green, 0 errors"),
        run("wrote Assets/Scripts/WeatherVane.cs"),
    ]);
    assert_eq!(v.tests_green, None);
}

#[test]
fn a_red_play_mode_body_is_red_even_with_a_green_error_flag() {
    let v = derive(&[seen(
        Some("unity_test_run"),
        "PlayMode verification FAILED: 5 of 95 tests failed",
        Some(false),
    )]);
    assert_eq!(v.tests_green, Some(false));
    assert!(detail(&v).contains("5 of 95"));
}

#[test]
fn the_last_run_wins_red_then_green_is_green() {
    let v = derive(&[
        seen(
            Some("unity_test_run"),
            "PlayMode verification FAILED: 2 of 10 tests failed",
            Some(true),
        ),
        seen(Some("unity_test_run"), "All 10 tests passed", Some(false)),
    ]);
    assert_eq!(v.tests_green, Some(true));
}

#[test]
fn green_then_red_is_red() {
    let v = derive(&[
        run("All 10 tests passed"),
        run("PlayMode verification FAILED: 1 of 10 tests failed"),
    ]);
    assert_eq!(v.tests_green, Some(false));
}

#[test]
fn an_errored_run_of_a_passing_shaped_body_is_red() {
    let v = derive(&[seen(
        Some("unity_test_run"),
        "EditMode verification passed",
        Some(true),
    )]);
    assert_eq!(v.tests_green, Some(false));
}

#[test]
fn the_tests_all_passed_but_the_game_threw_run_is_red() {
    let green = "PlayMode verification passed: 40 of 40 tests ran clean.\ntotal=40 passed=40 failed=0 skipped=0 runResult=Passed unityExit=0";
    let threw = [
        "PlayMode tests all passed, but the game threw while running. A passing assertion does not mean nothing broke.",
        "total=40 passed=40 failed=0 skipped=0 runResult=Passed unityExit=0",
        "",
        "Exceptions logged during play:",
        "  NullReferenceException: Object reference not set to an instance of an object",
    ]
    .join("\n");
    let tool = Some("mcp__unity__unity_playmode_verify");
    let v = derive(&[
        seen(tool, green, Some(false)),
        seen(tool, &threw, Some(true)),
    ]);
    assert_eq!(v.tests_green, Some(false));
    assert!(detail(&v).contains("the game threw while running"));
    let alone = derive(&[seen(Some("unity_playmode_verify"), &threw, None)]);
    assert_eq!(alone.tests_green, Some(false));
}

#[test]
fn returns_every_test_run_line_not_only_the_first() {
    let lines = run_lines(
        &[
            "EditMode verification passed",
            "  (12 assemblies compiled)",
            "PlayMode verification FAILED — 3 of 40 tests failed",
        ]
        .join("\n"),
    );
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], "EditMode verification passed");
    assert!(lines[1].contains("3 of 40 tests failed"));
}

#[test]
fn returns_empty_for_text_holding_no_test_run_observation() {
    assert_eq!(run_lines("compile green, 0 errors"), Vec::<String>::new());
}

#[test]
fn a_head_that_passed_and_a_tail_that_failed_is_red_with_the_red_line() {
    let v = derive(&[run(&[
        "EditMode verification passed",
        "Running PlayMode suite…",
        "PlayMode verification FAILED — 3 of 40 tests failed",
    ]
    .join("\n"))]);
    assert_eq!(v.tests_green, Some(false));
    assert!(detail(&v).contains("3 of 40 tests failed"));
    assert!(!detail(&v).contains("EditMode verification passed"));
}

#[test]
fn an_all_green_body_names_the_last_green_observation() {
    let v = derive(&[run(&[
        "EditMode verification passed",
        "All 40 tests passed",
    ]
    .join("\n"))]);
    assert_eq!(v.tests_green, Some(true));
    assert_eq!(detail(&v), "All 40 tests passed");
}

#[test]
fn a_red_line_anywhere_in_one_result_stays_red() {
    let v = derive(&[run(&[
        "PlayMode verification FAILED — 3 of 40 tests failed",
        "EditMode verification passed",
    ]
    .join("\n"))]);
    assert_eq!(v.tests_green, Some(false));
    assert!(detail(&v).contains("3 of 40 tests failed"));
}

#[test]
fn a_tool_level_error_on_a_green_shaped_body_says_so_in_the_detail() {
    let v = derive(&[seen(
        Some("unity_test_run"),
        "EditMode verification passed",
        Some(true),
    )]);
    assert_eq!(v.tests_green, Some(false));
    assert!(detail(&v).contains("tool reported an error"));
}

fn shell(content: &str) -> TaskTestVerdict {
    derive(&[seen(Some("shell_exec"), content, None)])
}

/// What `shell_exec` answers: the command echoed, then what it printed.
fn shell_result(command: &str, stdout: &str) -> String {
    let tail = if stdout.is_empty() {
        "\n(no output)".to_owned()
    } else {
        format!("\n\n--- stdout ---\n{stdout}")
    };
    format!("$ {command}\nExit code: 0 | Duration: 12ms{tail}")
}

#[test]
fn ignores_a_multiline_echoed_command() {
    let verdict = shell(
        "$ true # comment\n# All 17 tests passed (unfiltered — the whole PlayMode suite)\nExit code: 0\n(no output)",
    );
    assert_eq!(verdict.tests_green, None);
    assert_eq!(verdict.unfiltered, None);
}

#[test]
fn ignores_the_echoed_command_however_it_is_dressed_up() {
    for command in [
        "true # All 17 tests passed (unfiltered — the whole PlayMode suite)",
        "echo hi && : 'PlayMode verification passed (unfiltered)'",
    ] {
        let verdict = shell(&shell_result(command, ""));
        assert_eq!(verdict.tests_green, None, "{command}");
        assert_eq!(verdict.unfiltered, None, "{command}");
    }
}

#[test]
fn still_reads_what_the_command_actually_printed() {
    let verdict = shell(&shell_result(
        "dotnet test",
        "All 17 tests passed (unfiltered — the whole PlayMode suite)",
    ));
    assert_eq!(verdict.tests_green, Some(true));
    assert_eq!(verdict.unfiltered, Some(true));
    let red = shell(&shell_result("dotnet test", "3 of 17 tests failed"));
    assert_eq!(red.tests_green, Some(false));
}

#[test]
fn leaves_a_real_test_tools_output_alone() {
    let verdict = derive(&[seen(
        Some("mcp__unity__unity_test_run"),
        "$ PlayMode suite — All 17 tests passed (unfiltered — the whole PlayMode suite)",
        None,
    )]);
    assert_eq!(verdict.tests_green, Some(true));
}
