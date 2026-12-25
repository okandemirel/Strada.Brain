//! `src/agents/autonomy/shell-verification-status.test.ts`.

mod self_verification_common;

use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_verify::agents::autonomy::self_verification::{SelfVerification, shell_verification};
use self_verification_common::*;

const DOTNET_FAILED: &str = concat!(
    "  Failed Game.Tests.BoardTests.ClearsRow [4 ms]\n",
    "  Error Message:\n",
    "   Assert.AreEqual failed. Expected:<3>. Actual:<2>.\n",
    "\n",
    "Failed!  - Failed:     1, Passed:    10, Skipped:     0, Total:    11, Duration: 52 ms - Game.Tests.dll (net8.0)",
);

const DOTNET_PASSED: &str = "Passed!  - Failed:     0, Passed:    11, Skipped:     0, Total:    11, Duration: 48 ms - Game.Tests.dll (net8.0)";

fn shell_result(command: &str, stdout: &str) -> ToolResult {
    let content =
        format!("$ {command}\nExit code: 0 | Duration: 900ms\n\n--- stdout ---\n{stdout}");
    with_meta(res("s", &content, false), "exitCode", 0.0)
}

fn run(v: &mut SelfVerification, command: &str, stdout: &str) {
    track(
        v,
        "shell_exec",
        &string_input("command", command),
        &shell_result(command, stdout),
    );
}

fn wrote_tests() -> SelfVerification {
    let mut v = SelfVerification::new();
    write_file(&mut v, "w", "Assets/Tests/BoardTests.cs");
    assert!(v.needs_verification());
    v
}

fn keeps_the_gates_open(command: &str, stdout: &str) {
    let mut v = wrote_tests();
    run(&mut v, command, stdout);
    assert_ne!(state(&v).last_build_ok, Some(true));
    assert_eq!(state(&v).pending_files.len(), 1);
    assert!(v.needs_verification());
    let text = prompt(&mut v);
    assert!(
        ["TESTS FAILING", "TESTS NOT RUN", "VERIFICATION REQUIRED"]
            .iter()
            .any(|heading| text.contains(heading)),
        "{text}"
    );
}

fn classifies(command: &str, expected: &str) {
    assert_eq!(
        shell_verification(command).map(|run| run.as_str()).ok(),
        Some(expected),
        "{command:?}"
    );
}

#[test]
fn a_failing_run_that_exits_0_through_dotnet_test_2_1_pipe_tail_5_keeps_the_gates_open() {
    keeps_the_gates_open(r#"dotnet test 2>&1 | tail -5"#, DOTNET_FAILED);
}

#[test]
fn a_failing_run_that_exits_0_through_dotnet_test_or_true_keeps_the_gates_open() {
    keeps_the_gates_open(r#"dotnet test || true"#, DOTNET_FAILED);
}

#[test]
fn a_failing_run_that_exits_0_through_dotnet_test_then_echo_done_keeps_the_gates_open() {
    keeps_the_gates_open(
        r#"dotnet test; echo done"#,
        &format!("{DOTNET_FAILED}\ndone"),
    );
}

#[test]
fn a_failing_run_that_exits_0_through_npx_vitest_run_pipe_tail_3_keeps_the_gates_open() {
    keeps_the_gates_open(
        r#"npx vitest run | tail -3"#,
        " Test Files  1 failed | 2 passed (3)\n      Tests  2 failed | 9 passed (11)\n   Duration  1.2s",
    );
}

#[test]
fn a_failing_run_that_exits_0_through_npx_jest_pipe_tail_4_keeps_the_gates_open() {
    keeps_the_gates_open(
        r#"npx jest | tail -4"#,
        "Test Suites: 1 failed, 1 passed, 2 total\nTests:       2 failed, 5 passed, 7 total",
    );
}

#[test]
fn a_failing_run_that_exits_0_through_pytest_q_or_true_keeps_the_gates_open() {
    keeps_the_gates_open(
        r#"pytest -q || true"#,
        "F.....\n1 failed, 5 passed in 0.12s",
    );
}

#[test]
fn a_masked_run_with_nothing_to_show_for_itself_settles_nothing() {
    let mut v = wrote_tests();
    run(&mut v, "dotnet build | tail -1", "");
    assert_eq!(state(&v).last_build_ok, None);
    assert!(v.needs_verification());
}

#[test]
fn a_masked_run_that_printed_a_passing_verdict_and_no_failure_still_settles_the_debt() {
    let mut v = wrote_tests();
    run(&mut v, "dotnet test 2>&1 | tail -3", DOTNET_PASSED);
    assert_eq!(state(&v).last_build_ok, Some(true));
    assert!(!v.needs_verification());
}

#[test]
fn a_verifier_whose_status_is_the_line_s_is_still_believed_on_a_silent_exit_0() {
    let mut v = wrote_tests();
    run(&mut v, "cd Game && dotnet test", "");
    assert_eq!(state(&v).last_build_ok, Some(true));
}

#[test]
fn dotnet_test_is_ran() {
    classifies("dotnet test", "ran");
}

#[test]
fn cd_game_and_dotnet_test_is_ran() {
    classifies("cd Game && dotnet test", "ran");
}

#[test]
fn dotnet_build_and_echo_ok_is_ran() {
    classifies("dotnet build && echo ok", "ran");
}

#[test]
fn cat_list_pipe_dotnet_test_is_ran() {
    classifies("cat list | dotnet test", "ran");
}

#[test]
fn dotnet_build_semi_is_ran() {
    classifies("dotnet build;", "ran");
}

#[test]
fn dotnet_test_pipe_tail_5_is_maybe() {
    classifies("dotnet test | tail -5", "maybe");
}

#[test]
fn dotnet_test_pipe_both_tail_5_is_maybe() {
    classifies("dotnet test |& tail -5", "maybe");
}

#[test]
fn dotnet_test_or_true_is_maybe() {
    classifies("dotnet test || true", "maybe");
}

#[test]
fn dotnet_test_semi_echo_done_is_maybe() {
    classifies("dotnet test; echo done", "maybe");
}

#[test]
fn dotnet_test_newline_echo_done_is_maybe() {
    classifies("dotnet test\necho done", "maybe");
}

#[test]
fn dotnet_test_amp_wait_is_maybe() {
    classifies("dotnet test & wait", "maybe");
}

#[test]
fn dotnet_build_and_echo_ok_or_true_is_maybe() {
    classifies("dotnet build && echo ok || true", "maybe");
}

#[test]
fn subshell_dotnet_test_or_true_is_maybe() {
    classifies("(dotnet test) || true", "maybe");
}

#[test]
fn false_or_dotnet_build_is_maybe() {
    classifies("false || dotnet build", "maybe");
}

#[test]
fn dotnet_build_semi_dotnet_test_is_maybe() {
    classifies("dotnet build; dotnet test", "maybe");
}

#[test]
fn true_or_dotnet_build_is_no() {
    classifies("true || dotnet build", "no");
}

#[test]
fn false_and_dotnet_build_semi_true_is_no() {
    classifies("false && dotnet build; true", "no");
}

#[test]
fn echo_quote_dotnet_test_pipe_tail_quote_is_no() {
    classifies("echo 'dotnet test | tail'", "no");
}

#[test]
fn dotnet_test_quote_unterminated_is_no() {
    classifies("dotnet test 'unterminated", "no");
}

#[test]
fn python_m_unittest_is_ran() {
    classifies("python -m unittest", "ran");
}

#[test]
fn python3_manage_py_test_is_ran() {
    classifies("python3 manage.py test", "ran");
}

#[test]
fn go_vet_is_ran() {
    classifies("go vet ./...", "ran");
}

#[test]
fn go_run_main_go_is_no() {
    classifies("go run main.go", "no");
}

#[test]
fn python_manage_py_runserver_is_no() {
    classifies("python manage.py runserver", "no");
}

#[test]
fn python_m_http_server_is_no() {
    classifies("python -m http.server", "no");
}
