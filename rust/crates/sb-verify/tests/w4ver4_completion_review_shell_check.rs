//! `src/agents/autonomy/completion-review-shell-check.test.ts` (#100): a `shell_exec` step counts
//! as a check by the command it ran, never by the words of its output.
//!
//! The loop (`recordStepResultsAndCheckReflection`) and `appendToSanitizedToolResult` are a later
//! wave's: `recorded` makes the steps as the loop does, and the injection is appended as it is.

#![allow(clippy::unwrap_used)]

mod review_common;

use review_common::{agent_state, step, verification};
use sb_contracts::agents::agent_state::{AgentState, StepResult};
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_js::JsString;
use sb_verify::agents::autonomy::completion_review::*;
use sb_verify::agents::autonomy::error_recovery::ErrorRecoveryEngine;

struct ShellRun {
    command: String,
    content: String,
    is_error: bool,
}

/// `shell_exec`'s own result format: the echo, the footer, then the streams.
fn shell_run(command: &str, exit_code: i32, stdout: &str, stderr: &str) -> ShellRun {
    let mut parts = vec![
        format!("$ {command}"),
        format!("Exit code: {exit_code} | Duration: 40ms"),
    ];
    if !stdout.is_empty() {
        parts.push(format!("\n--- stdout ---\n{stdout}"));
    }
    if !stderr.is_empty() {
        parts.push(format!("\n--- stderr ---\n{stderr}"));
    }
    ShellRun {
        command: command.to_owned(),
        content: parts.join("\n"),
        is_error: exit_code != 0,
    }
}

/// The step the loop records of the result as the orchestrator hands it on.
fn recorded(run: &ShellRun) -> AgentState {
    let mut result = ToolResult {
        tool_call_id: "call_0".to_owned(),
        content: run.content.as_str().into(),
        is_error: Some(run.is_error),
        metadata: None,
    };
    if let Some(analysis) = ErrorRecoveryEngine::new()
        .analyze("shell_exec", &result)
        .unwrap()
    {
        result.content.push(&analysis.recovery_injection);
    }
    let mut made = step("shell_exec", !run.is_error, "", 1.0);
    made.summary = result.content.slice(0, Some(200));
    made.command = Some(run.command.as_str().into());
    state_of(vec![made])
}

fn state_of(steps: Vec<StepResult>) -> AgentState {
    let mut state = agent_state("Make app.js print LANTERN", steps);
    state.iteration = 0.0;
    state
}

fn verification_step_count(state: &AgentState) -> usize {
    collect_completion_review_evidence(&CompletionEvidenceParams {
        state,
        verification_state: &verification(&[], None, None),
        log_entries: &[],
        chat_id: "chat-lantern",
        task_started_at_ms: 0.0,
        project_path: None,
    })
    .unwrap()
    .verification_step_count
}

/// What the old reading counted as a check in a step's summary.
fn has_output_word(summary: &JsString) -> bool {
    const WORDS: [&str; 12] = [
        "test",
        "build",
        "check",
        "lint",
        "typecheck",
        "verify",
        "compile",
        "tsc",
        "eslint",
        "vitest",
        "jest",
        "pytest",
    ];
    sb_js::to_lower_case(&summary.to_string_lossy())
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|word| WORDS.contains(&word))
}

#[test]
fn s_is_not_a_check() {
    for (label, stderr) in [
        (
            "a crash with a short stderr, and the error recovery's hint",
            "ReferenceError: lantern is not defined\n",
        ),
        (
            "a crash whose trace names a strada-vitest temp path",
            "/tmp/strada-vitest-k3/app.js:1\nconsole.log(lantern.glow)\n            ^\n\nReferenceError: lantern is not defined\n",
        ),
    ] {
        let state = recorded(&shell_run("node app.js", 1, "", stderr));
        // The fixture is the case: the head a step keeps carries the words.
        assert!(has_output_word(&state.step_results[0].summary), "{label}");
        assert_eq!(verification_step_count(&state), 0, "{label}");
    }
}

#[test]
fn j_names_a_check_word_but_runs_no_check() {
    for (command, stdout) in [
        ("ls tests/", "lantern.test.js\nglow.test.js\n"),
        ("mkdir build", ""),
        ("cat check.log", "lint ok, build ok, test ok\n"),
        ("grep test src/app.js", "// test the lantern glow\n"),
        ("echo npm test", "npm test\n"),
    ] {
        let state = recorded(&shell_run(command, 0, stdout, ""));
        assert!(has_output_word(&state.step_results[0].summary), "{command}");
        assert_eq!(verification_step_count(&state), 0, "{command}");
    }
}

#[test]
fn j_is_a_check() {
    for (command, stdout) in [
        ("npm test", "Tests  12 passed (12)\n"),
        ("pytest", "============ 4 passed in 0.12s ============\n"),
        ("cd app && npm test", "Tests  12 passed (12)\n"),
        ("npm run typecheck", ""),
        ("npm run lint", ""),
        ("npm run build", "built in 1.2s\n"),
        ("npx vitest run", "Tests  12 passed (12)\n"),
        ("npx jest", "Tests:       3 passed, 3 total\n"),
        ("npx tsc --noEmit", ""),
        ("tsc", ""),
        ("python -m pytest -q", "4 passed in 0.12s\n"),
        ("python -m unittest", "Ran 4 tests in 0.002s\n\nOK\n"),
        ("python manage.py test", "Ran 4 tests in 0.010s\n\nOK\n"),
        ("go test ./...", "ok  \tlantern\t0.01s\n"),
        ("go vet ./...", ""),
        ("go build ./...", ""),
        ("cargo test", "test result: ok. 4 passed; 0 failed\n"),
        (
            "cargo check",
            "Finished dev [unoptimized] target(s) in 0.4s\n",
        ),
        ("make test", "4 passed\n"),
        (
            "dotnet build",
            "Build succeeded.\n    0 Warning(s)\n    0 Error(s)\n",
        ),
        (
            "dotnet test",
            "Passed!  - Failed: 0, Passed: 4, Skipped: 0, Total: 4\n",
        ),
    ] {
        let state = recorded(&shell_run(command, 0, stdout, ""));
        assert_eq!(verification_step_count(&state), 1, "{command}");
    }
}

#[test]
fn a_failing_check_still_counts_it_ran_and_answered_red() {
    let run = shell_run("npm test", 1, "Tests  1 failed | 11 passed (12)\n", "");
    assert_eq!(verification_step_count(&recorded(&run)), 1);
}

#[test]
fn a_shell_step_with_no_recorded_command_is_not_a_check_whatever_its_summary_says() {
    let summary =
        "$ npm test\nExit code: 0 | Duration: 900ms\n\n--- stdout ---\nTests  12 passed (12)";
    let state = state_of(vec![step("shell_exec", true, summary, 1.0)]);
    assert_eq!(verification_step_count(&state), 0);
}
