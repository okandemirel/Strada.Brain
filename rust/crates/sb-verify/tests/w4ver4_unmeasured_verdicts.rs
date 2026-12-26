//! `src/agents/autonomy/unmeasured-verdicts.test.ts`: a verdict names what it measured. A red
//! stays red, a run that measured nothing says so, and neither is mistaken for the other.

#![allow(clippy::unwrap_used)]

mod review_common;
mod self_verification_common;

use review_common::{agent_state, js, review_task, step, verification};
use sb_contracts::agent_core::routing::routing_types::{TaskComplexity, TaskCriticality};
use sb_contracts::agents::agent_state::StepResult;
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_js::json::{Object, Value, stringify_pretty};
use sb_js::{JsString, date::to_iso_string};
use sb_verify::agents::autonomy::completion_review::*;
use sb_verify::agents::autonomy::constants::{StallClass, stall_class_of};
use sb_verify::agents::autonomy::control_loop_tracker::*;
use sb_verify::agents::autonomy::self_verification::*;
use sb_verify::agents::autonomy::verifier_pipeline::*;
use self_verification_common::{has, obj, res, track, with_meta};

fn ok(content: &str) -> ToolResult {
    res("t", content, false)
}

fn err(content: &str) -> ToolResult {
    res("t", content, true)
}

fn tracked(v: &mut SelfVerification, tool: &str, result: &ToolResult) {
    track(v, tool, &Object::new(), result);
}

fn shell(v: &mut SelfVerification, command: &str, result: &ToolResult) {
    let mut input = Object::new();
    input.insert("command", command);
    track(v, "shell_exec", &input, result);
}

fn wrote(paths: &[&str]) -> SelfVerification {
    let mut v = SelfVerification::new();
    for path in paths {
        let mut input = Object::new();
        input.insert("path", *path);
        track(&mut v, "file_write", &input, &ok("written"));
    }
    v
}

const PLAYER: &str = "Assets/Scripts/Player.cs";
const TESTS: &str = "Assets/Tests/PlayerTests.cs";
const UNDECLARED: &str = "error CS0103: The name 'Speed' does not exist";
const BRIDGE_DOWN: &str = "Unity bridge unavailable. Start Unity Editor to use this tool.";

fn prompt(v: &mut SelfVerification) -> String {
    v.get_prompt().unwrap().to_string_lossy()
}

fn build_ok(v: &SelfVerification) -> Option<bool> {
    v.get_state().last_build_ok
}

fn pending(v: &SelfVerification, path: &str) -> bool {
    has(&v.get_state().pending_files, path)
}

fn record(members: &[(&str, Value)]) -> Value {
    Value::Object(
        members
            .iter()
            .map(|(k, v)| (JsString::from(*k), v.clone()))
            .collect(),
    )
}

/// The record Strada.MCP's `SerializeRecord` returns, as the bridge tool stringifies it.
fn unity_test_record(result: &str, passed: u32, failed: u32) -> String {
    let s = |text: &str| Value::from(text);
    let n = |number: u32| Value::from(f64::from(number));
    let test = |name: String, status: &str| {
        record(&[
            ("name", s(&name)),
            ("fullName", s(&format!("Game.Tests.{name}"))),
            ("status", s(status)),
            ("resultState", s(status)),
        ])
    };
    let failures: Vec<Value> = (0..failed)
        .map(|i| test(format!("Fails{i}"), "Failed"))
        .collect();
    let mut tests: Vec<Value> = (0..passed)
        .map(|i| test(format!("Passes{i}"), "Passed"))
        .collect();
    tests.extend(failures.iter().cloned());
    let executed = passed + failed;
    let body = record(&[
        ("available", Value::from(true)),
        ("runId", s("3f2a")),
        ("mode", s("edit")),
        ("status", s("completed")),
        ("result", s(result)),
        ("createdAt", n(1)),
        ("startedAt", n(2)),
        ("finishedAt", n(3)),
        (
            "summary",
            record(&[
                ("passed", n(passed)),
                ("failed", n(failed)),
                ("skipped", n(0)),
                ("inconclusive", n(0)),
                ("total", n(executed)),
                ("executed", n(executed)),
                ("status", s(result)),
            ]),
        ),
        ("tests", Value::Array(tests)),
        ("failedTests", Value::Array(failures)),
    ]);
    stringify_pretty(&body, "  ").unwrap()
}

const DRAFT: &str = "Verified: the project compiles and all 12 PlayMode tests passed. Completed.";

fn pipeline(
    prompt: &str,
    draft: &str,
    steps: Vec<StepResult>,
    verification_state: &VerificationState,
    log_entries: &[ReviewLogEntry],
    started: f64,
) -> VerifierPipelinePlan {
    let mut state = agent_state("Fix the failing PlayMode check", steps);
    state.iteration = 2.0;
    state.plan = Some(js("Verify the change"));
    plan_verifier_pipeline(&VerifierPipelineParams {
        prompt: &js(prompt),
        draft: &js(draft),
        state: &state,
        task: &review_task("debugging", TaskComplexity::Complex, TaskCriticality::High),
        verification_state,
        build_verification_gate: None,
        conformance_gate: None,
        log_entries,
        chat_id: "chat-unmeasured",
        task_started_at_ms: started,
        build_tools_available: None,
        available_tool_names: None,
        project_path: None,
        tools_root: None,
    })
    .unwrap()
}

fn plan_drafted(steps: Vec<StepResult>, draft: &str) -> VerifierPipelinePlan {
    pipeline(
        "Fix the PlayMode failure",
        draft,
        steps,
        &verification(&[], Some(true), None),
        &[],
        500.0,
    )
}

fn plan(steps: Vec<StepResult>) -> VerifierPipelinePlan {
    plan_drafted(steps, DRAFT)
}

fn gate(p: &VerifierPipelinePlan) -> String {
    p.gate
        .as_ref()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn verification_step(tool: &str) -> bool {
    is_verification_step(tool, None).unwrap()
}

#[test]
fn counts_the_snake_case_verifiers_and_not_the_tools_that_only_inspect() {
    for tool in [
        "dotnet_build",
        "dotnet_test",
        "unity_verify_change",
        "unity_compile_status",
        "unity_playmode_verify",
        "unity_test_run",
        "unity_build_player",
    ] {
        assert!(verification_step(tool), "{tool}");
    }
    for tool in [
        "unity_console_read",
        "unity_test_results",
        "unity_test_list",
        "unity_build_settings",
        "csharp_symbol_search",
        "file_read",
        "unity_install_player",
    ] {
        assert!(!verification_step(tool), "{tool}");
    }
}

#[test]
fn does_not_accuse_a_run_that_verified_and_changed_nothing_of_no_work_evidence() {
    reset_no_work_evidence_gates();
    let steps = vec![
        step("unity_verify_change", true, "compile clean", 1_000.0),
        step(
            "unity_playmode_verify",
            true,
            "12 of 12 tests passed",
            1_100.0,
        ),
    ];
    let first = plan(steps.clone());
    assert_eq!(first.evidence.verification_step_count, 2);
    assert!(!gate(&first).contains("NO WORK EVIDENCE"));
    plan(steps.clone());
    assert_ne!(
        plan(steps).initial_decision,
        VerifierPipelineDecision::Replan
    );
}

#[test]
fn still_finds_no_work_in_a_run_that_only_inspected() {
    reset_no_work_evidence_gates();
    let first = plan(vec![
        step("unity_console_read", true, "[]", 1_000.0),
        step("unity_test_results", true, r#"{"status":"idle"}"#, 1_100.0),
    ]);
    assert_eq!(first.evidence.verification_step_count, 0);
    assert!(gate(&first).contains("NO WORK EVIDENCE"));
}

fn duplicate(n: u32) -> StepResult {
    step(
        "dotnet_build",
        false,
        "error CS0101: the namespace already contains a definition",
        1_000.0 + f64::from(n),
    )
}

#[test]
fn ends_a_same_error_streak_at_a_clean_compile_and_not_at_a_console_read() {
    let clean = step("dotnet_build", true, "Build succeeded. 0 Error(s)", 2_000.0);
    let repaired = plan_drafted(
        vec![duplicate(1), duplicate(2), duplicate(3), clean],
        "Fixed the duplicate definition; the build is clean.",
    );
    assert_ne!(repaired.initial_decision, VerifierPipelineDecision::Replan);
    assert_eq!(repaired.evidence.consecutive_same_errors, 0);

    let read = step("unity_console_read", true, "[]", 1_500.0);
    let read_between = plan_drafted(
        vec![duplicate(1), duplicate(2), read, duplicate(3)],
        "Fixed the duplicate definition.",
    );
    assert_eq!(
        read_between.initial_decision,
        VerifierPipelineDecision::Replan
    );
    assert_eq!(read_between.evidence.consecutive_same_errors, 3);
}

#[test]
fn keeps_every_gate_open_when_unity_test_run_returns_a_completed_failed_suite_with_no_error_flag() {
    let mut v = wrote(&[PLAYER, TESTS]);
    let mut input = Object::new();
    input.insert("mode", "edit");
    let failed = unity_test_record("Failed", 3, 2);
    track(&mut v, "unity_test_run", &input, &ok(&failed));
    assert!(v.needs_verification());
    assert_eq!(build_ok(&v), Some(false));
    assert!(prompt(&mut v).contains("[TESTS FAILING]"));
}

#[test]
fn reads_the_verdict_from_the_head_of_a_record_the_transcript_truncated() {
    let mut v = wrote(&[TESTS]);
    let record = JsString::from(unity_test_record("Failed", 200, 1).as_str());
    let head = record.slice(0, Some(900)).to_string_lossy();
    let tail = record.slice(-300, None).to_string_lossy();
    tracked(
        &mut v,
        "unity_test_run",
        &ok(&format!("{head}\n... (truncated)\n{tail}")),
    );
    assert!(prompt(&mut v).contains("[TESTS FAILING]"));
}

#[test]
fn keeps_a_red_record_red_when_it_is_read_back_with_unity_test_results() {
    let mut v = wrote(&[PLAYER]);
    tracked(&mut v, "unity_verify_change", &ok("compile green"));
    assert!(!v.needs_verification());
    let failed = unity_test_record("Failed", 3, 2);
    tracked(&mut v, "unity_test_results", &ok(&failed));
    assert!(v.needs_verification());
    assert!(prompt(&mut v).contains("[TESTS FAILING]"));
}

#[test]
fn settles_on_a_suite_that_ran_and_passed() {
    let mut v = wrote(&[PLAYER, TESTS]);
    let passed = unity_test_record("Passed", 5, 0);
    let mut input = Object::new();
    input.insert("mode", "edit");
    track(&mut v, "unity_test_run", &input, &ok(&passed));
    assert!(!v.needs_verification());
    assert_eq!(build_ok(&v), Some(true));
}

#[test]
fn does_not_call_a_suite_that_executed_nothing_or_an_inconclusive_one_a_pass() {
    for body in [
        unity_test_record("Passed", 0, 0),
        unity_test_record("Inconclusive", 4, 0),
    ] {
        let mut v = wrote(&[PLAYER, TESTS]);
        tracked(&mut v, "unity_test_run", &ok(&body));
        assert!(v.needs_verification());
        assert_eq!(build_ok(&v), None);
        assert!(pending(&v, PLAYER));
    }
}

#[test]
fn keeps_the_compile_debt_after_a_build_settings_read_a_test_list_or_an_idle_results_read() {
    let stale_green = unity_test_record("Passed", 5, 0);
    for (tool, body) in [
        (
            "unity_build_settings",
            "Build Settings:\n  Target: StandaloneOSX\n  Scenes: 2\n{\"scenes\":[\"Assets/Scenes/Windmill.unity\"]}",
        ),
        (
            "unity_test_list",
            "{\n  \"available\": true,\n  \"mode\": \"edit\",\n  \"tests\": []\n}",
        ),
        (
            "unity_test_results",
            "{\n  \"status\": \"idle\",\n  \"runId\": null\n}",
        ),
        // A stale green record is no compile of this tree either.
        ("unity_test_results", stale_green.as_str()),
    ] {
        let mut v = wrote(&[PLAYER]);
        track(&mut v, tool, &obj(r#"{"action":"get"}"#), &ok(body));
        assert!(v.needs_verification(), "{tool}");
        assert_eq!(build_ok(&v), None, "{tool}");
        assert!(pending(&v, PLAYER), "{tool}");
    }
}

/// Strada.MCP's compile status when nothing could verify the project.
const UNAVAILABLE: &str = "{\n  \"source\": \"unavailable\",\n  \"bridgeMethod\": \"editor.compileStatus\",\n  \"verified\": false,\n  \"message\": \"Compile status is UNKNOWN — nothing could verify this project.\",\n  \"compile\": {\n    \"isCompiling\": false,\n    \"isReloading\": false,\n    \"lastSucceeded\": null,\n    \"compileIssueCount\": null\n  }\n}";

#[test]
fn does_not_take_an_idle_or_an_unverified_compile_status_for_a_verdict() {
    for body in [r#"{"status":"idle"}"#, UNAVAILABLE] {
        let mut v = wrote(&[PLAYER]);
        tracked(&mut v, "unity_compile_status", &ok(body));
        assert!(v.needs_verification(), "{body}");
        assert_eq!(build_ok(&v), None, "{body}");
    }
}

#[test]
fn still_takes_a_verified_compile_status_for_one_green_or_red() {
    let mut green = wrote(&[PLAYER]);
    tracked(
        &mut green,
        "unity_compile_status",
        &ok(
            r#"{"source":"bridge","verified":true,"compile":{"isCompiling":false,"lastSucceeded":true,"compileIssueCount":0}}"#,
        ),
    );
    assert!(!green.needs_verification());
    let mut red = wrote(&[PLAYER]);
    tracked(
        &mut red,
        "unity_compile_status",
        &ok(
            r#"{"source":"bridge","verified":true,"compile":{"isCompiling":false,"lastSucceeded":false,"compileIssueCount":2}}"#,
        ),
    );
    assert_eq!(build_ok(&red), Some(false));
}

#[test]
fn keeps_an_earlier_failed_step_in_the_completion_review() {
    let mut v = wrote(&["Assets/Art/Windmill.png"]);
    let failed_at = sb_rt::date_now() - 1_000.0;
    tracked(
        &mut v,
        "unity_compile_status",
        &ok(r#"{"status":"unknown"}"#),
    );
    assert_eq!(v.get_state().last_verification_at, None);
    let mut state = agent_state(
        "Fix the failing PlayMode check",
        vec![step(
            "unity_generate_sprite",
            false,
            "generator refused the prompt",
            failed_at,
        )],
    );
    state.iteration = 2.0;
    let evidence = collect_completion_review_evidence(&CompletionEvidenceParams {
        state: &state,
        verification_state: &v.get_state(),
        log_entries: &[],
        chat_id: "chat-unmeasured",
        task_started_at_ms: failed_at - 5_000.0,
        project_path: None,
    })
    .unwrap();
    assert_eq!(
        evidence.recent_failures,
        [js("unity_generate_sprite: generator refused the prompt")]
    );
}

#[test]
fn does_not_turn_a_red_build_into_an_unknown_one() {
    let mut v = wrote(&[PLAYER]);
    tracked(&mut v, "unity_verify_change", &err(UNDECLARED));
    assert_eq!(build_ok(&v), Some(false));
    tracked(
        &mut v,
        "unity_compile_status",
        &ok(r#"{"compile":{"isCompiling":true}}"#),
    );
    assert_eq!(build_ok(&v), Some(false));
}

#[test]
fn still_moves_the_review_window_on_a_conclusive_verification() {
    let mut v = wrote(&[PLAYER]);
    tracked(&mut v, "unity_verify_change", &ok("compile green"));
    assert!(v.get_state().last_verification_at.is_some());
}

#[test]
fn records_neither_a_failing_build_nor_failing_tests_and_says_the_run_was_not_measured() {
    let rerun = "{\n  \"status\": \"timeout\",\n  \"runId\": \"3f2a\",\n  \"lastKnown\": {\n    \"status\": \"running\",\n    \"result\": null\n  }\n}";
    let never_ran = [
        (
            "unity_playmode_verify",
            err(
                "Error in unity_playmode_verify (elapsed=600004ms): StradaMCP tool 'unity_playmode_verify' timed out after 600000ms — the underlying call was NOT cancelled and may still be running; a retry before it returns would overlap it. Input received: {}",
            ),
        ),
        ("unity_test_run", err(BRIDGE_DOWN)),
        (
            "unity_test_run",
            err("Unity bridge unavailable: bridge disconnected. required=[editor.testRun]"),
        ),
        (
            "unity_playmode_verify",
            err(
                "The previous 'unity_playmode_verify' call (started 4m ago) has not returned yet; retrying now would overlap it.",
            ),
        ),
        (
            "unity_test_run",
            err(
                "Invalid argument for 'unity_test_run': input did not match expected schema. Validation issues: mode: Invalid enum value.",
            ),
        ),
        (
            "unity_playmode_verify",
            err(
                "PlayMode tests never ran: ANOTHER Unity instance has this project open (Temp/UnityLockfile is held). Close it or wait, then retry — this is not a test problem.\nLast lines of the log:\n...",
            ),
        ),
        (
            "unity_playmode_verify",
            err(
                "PlayMode tests never ran to completion: Unity was KILLED at the tool's deadline before writing results — typically a cold Library import. Retry once. This is not evidence about the tests.\nLast lines of the log:\n...",
            ),
        ),
        ("unity_test_rerun_failed", err(rerun)),
        (
            "dotnet_test",
            with_meta(err("Test run aborted"), "timedOut", true),
        ),
        (
            "shell_exec",
            with_meta(err("$ npm test\nExit code: 127"), "exitCode", 127.0),
        ),
    ];
    for (tool, result) in never_ran {
        let content = result.content.to_string_lossy();
        let mut v = wrote(&[PLAYER, TESTS]);
        tracked(&mut v, "unity_verify_change", &ok("compile green"));
        if tool == "shell_exec" {
            shell(&mut v, "npm test", &result);
        } else {
            tracked(&mut v, tool, &result);
        }
        assert_eq!(build_ok(&v), Some(true), "{content}");
        assert_ne!(
            get_latest_global_build_state(None).last_build_ok,
            Some(false),
            "{content}"
        );
        let prompt = prompt(&mut v);
        assert!(!prompt.contains("[TESTS FAILING]"), "{content}");
        assert!(prompt.contains("[TESTS NOT RUN]"), "{content}");
        assert!(prompt.contains("NOT MEASURED"), "{content}");
        v.dispose();
    }
}

#[test]
fn counts_each_attempt_so_tooling_that_never_runs_still_lets_the_gate_close() {
    let mut v = wrote(&[TESTS]);
    for _ in 0..3 {
        tracked(&mut v, "unity_test_run", &err(BRIDGE_DOWN));
    }
    assert!(!prompt(&mut v).contains("[TESTS NOT RUN]"));
}

#[test]
fn keeps_a_real_red_red_whatever_its_output_says_about_time() {
    let mut red = wrote(&[TESTS]);
    tracked(
        &mut red,
        "unity_playmode_verify",
        &err("PlayMode verification FAILED: 2 of 5 tests failed"),
    );
    assert!(prompt(&mut red).contains("[TESTS FAILING]"));
    assert_eq!(build_ok(&red), Some(false));

    // A test that timed out is a failing test, not a runner that never started.
    let mut vitest = wrote(&["src/thing.test.ts"]);
    shell(
        &mut vitest,
        "npx vitest run src/thing.test.ts",
        &with_meta(
            err(
                "$ npx vitest run src/thing.test.ts\nExit code: 1 | Duration: 6000ms\n\n--- stdout ---\nError: Test timed out in 5000ms.\n Test Files  1 failed (1)\n      Tests  1 failed (1)",
            ),
            "exitCode",
            1.0,
        ),
    );
    assert!(prompt(&mut vitest).contains("[TESTS FAILING]"));

    // A runner killed at its timeout after it printed failures has failed.
    let mut killed = wrote(&["src/thing.test.ts"]);
    let mut result = with_meta(
        err(
            "$ npx vitest run\nExit code: 124\n\n--- stdout ---\n Test Files  1 failed (3)\n      Tests  2 failed (40)",
        ),
        "exitCode",
        124.0,
    );
    if let Some(metadata) = &mut result.metadata {
        metadata.insert("timedOut", true);
    }
    shell(&mut killed, "npx vitest run", &result);
    let said = prompt(&mut killed);
    assert!(said.contains("[TESTS FAILING]"));
    assert!(!said.contains("NOT MEASURED"));

    // A run that could not start does not wash out an earlier red.
    tracked(&mut red, "unity_playmode_verify", &err(BRIDGE_DOWN));
    assert!(prompt(&mut red).contains("[TESTS FAILING]"));
    assert_eq!(build_ok(&red), Some(false));

    // "Never ran" because the project does not compile is a compile verdict.
    let mut no_compile = wrote(&[PLAYER, TESTS]);
    tracked(
        &mut no_compile,
        "unity_playmode_verify",
        &err(
            "PlayMode tests never ran (Unity exit 1): the project does not compile, so the test runner was never reached.\nAssets/Scripts/Player.cs(3,5): error CS0103: The name 'Speed' does not exist",
        ),
    );
    assert_eq!(build_ok(&no_compile), Some(false));
    let said = prompt(&mut no_compile);
    assert!(said.contains("[TESTS FAILING]"));
    assert!(!said.contains("NOT MEASURED"));
}

#[test]
fn says_not_measured_after_a_non_answer_and_stops_saying_it_once_a_verifier_answers() {
    let mut v = wrote(&[PLAYER]);
    tracked(
        &mut v,
        "unity_compile_status",
        &ok(r#"{"status":"unknown"}"#),
    );
    let said = prompt(&mut v);
    assert!(said.contains("[VERIFICATION REQUIRED]"));
    assert!(said.contains("NOT MEASURED"));
    assert!(said.contains("unity_compile_status"));

    tracked(&mut v, "unity_verify_change", &err(UNDECLARED));
    assert!(!prompt(&mut v).contains("NOT MEASURED"));
    assert_eq!(build_ok(&v), Some(false));
}

#[test]
fn keeps_a_counted_compile_error_red_even_beside_verified_false() {
    let mut v = wrote(&[PLAYER]);
    tracked(
        &mut v,
        "unity_compile_status",
        &ok(r#"{"verified":false,"compile":{"compileIssueCount":2}}"#),
    );
    assert_eq!(build_ok(&v), Some(false));
}

#[test]
fn is_red_when_the_rerun_fails_and_nothing_when_it_found_nothing_to_run() {
    let rerun = "unity_test_rerun_failed";
    let mut red = wrote(&[PLAYER]);
    tracked(&mut red, rerun, &ok(&unity_test_record("Failed", 0, 1)));
    assert_eq!(build_ok(&red), Some(false));
    assert!(prompt(&mut red).contains("[TESTS FAILING]"));

    // A green rerun of the old failures is not a run of the tests just written.
    let mut green = wrote(&[TESTS]);
    tracked(&mut green, rerun, &ok(&unity_test_record("Passed", 2, 0)));
    assert!(prompt(&mut green).contains("[TESTS NOT RUN]"));

    let mut noop = wrote(&[PLAYER]);
    tracked(
        &mut noop,
        rerun,
        &ok(
            "{\n  \"status\": \"noop\",\n  \"detail\": \"No failed tests were found to rerun.\",\n  \"previousRunId\": null\n}",
        ),
    );
    assert!(noop.needs_verification());
    assert!(pending(&noop, PLAYER));
}

/// The unavailable compile status as the step list keeps it.
fn unavailable_head() -> String {
    JsString::from(UNAVAILABLE)
        .slice(0, Some(200))
        .to_string_lossy()
}

const FIXED: &str = "Fixed the null reference in Player; the project compiles. Done.";

fn read_player() -> StepResult {
    step("file_read", true, "read Assets/Scripts/Player.cs", 1_000.0)
}

#[test]
fn finds_no_work_in_a_run_whose_only_check_never_answered() {
    let unavailable = unavailable_head();
    for check in [
        step("unity_compile_status", true, &unavailable, 1_100.0),
        step(
            "unity_compile_status",
            true,
            r#"{"status":"unknown"}"#,
            1_100.0,
        ),
        step(
            "dotnet_test",
            true,
            "dotnet test (Debug)\n\nResult: NOT MEASURED\nNo test ran: dotnet test wrote no test report.",
            1_100.0,
        ),
        step(
            "shell_exec",
            false,
            "$ npm test\nExit code: 127 | Duration: 4ms\n\n--- stderr ---\nsh: npm: command not found",
            1_100.0,
        ),
    ] {
        reset_no_work_evidence_gates();
        let summary = check.summary.to_string_lossy();
        let p = plan_drafted(vec![read_player(), check], FIXED);
        assert_eq!(p.evidence.verification_step_count, 0, "{summary}");
        assert_ne!(
            p.initial_decision,
            VerifierPipelineDecision::Approve,
            "{summary}"
        );
    }
    // The ones that did not fail are asked for work; a failed call to reproduce first.
    reset_no_work_evidence_gates();
    let idle = plan_drafted(
        vec![step("unity_compile_status", true, &unavailable, 1_100.0)],
        "Fixed it; the project compiles. Done.",
    );
    assert!(gate(&idle).contains("NO WORK EVIDENCE"));
    reset_no_work_evidence_gates();
    let bridge_down = plan(vec![step("unity_test_run", false, BRIDGE_DOWN, 1_100.0)]);
    assert_eq!(bridge_down.evidence.verification_step_count, 0);
    assert_ne!(
        bridge_down.initial_decision,
        VerifierPipelineDecision::Approve
    );
}

#[test]
fn still_counts_a_check_that_answered_red_or_green() {
    let failed_record = JsString::from(unity_test_record("Failed", 3, 2).as_str())
        .slice(0, Some(200))
        .to_string_lossy();
    for check in [
        step("unity_verify_change", false, UNDECLARED, 1_100.0),
        step(
            "unity_compile_status",
            true,
            r#"{"source":"bridge","verified":true,"compile":{"lastSucceeded":false,"compileIssueCount":2}}"#,
            1_100.0,
        ),
        step("unity_test_run", true, &failed_record, 1_100.0),
        // A record whose counts the step list cut off is still the run it reports.
        step(
            "unity_test_run",
            true,
            "{\n  \"available\": true,\n  \"runId\": \"4f3c2a1b9e8d4c7f8a6b5c4d3e2f1a0b\",\n  \"mode\": \"edit\",\n  \"status\": \"completed\",\n  \"result\": \"Passed\",\n  \"createdAt\": 1760000000000,\n  \"startedAt\": 1760000000123,\n  \"finishedAt\": 17",
            1_100.0,
        ),
        step(
            "dotnet_build",
            true,
            "dotnet build (Debug)\nExit code: 0\nBuild succeeded. 0 Error(s)",
            1_100.0,
        ),
    ] {
        reset_no_work_evidence_gates();
        let summary = check.summary.to_string_lossy();
        let p = plan_drafted(vec![read_player(), check], FIXED);
        assert_eq!(p.evidence.verification_step_count, 1, "{summary}");
        assert!(!gate(&p).contains("NO WORK EVIDENCE"), "{summary}");
    }
}

#[test]
fn does_not_end_a_same_error_streak_at_a_check_that_answered_without_a_verdict_or_answered_red() {
    for between in [
        r#"{"status":"unknown"}"#,
        &unavailable_head(),
        r#"{"success":false,"compileIssueCount":2}"#,
    ] {
        let check = step("unity_compile_status", true, between, 1_500.0);
        let p = plan_drafted(
            vec![duplicate(1), duplicate(2), check, duplicate(3)],
            "Fixed the duplicate definition.",
        );
        assert_eq!(p.evidence.consecutive_same_errors, 3, "{between}");
        assert_eq!(
            p.initial_decision,
            VerifierPipelineDecision::Replan,
            "{between}"
        );
    }
}

#[test]
fn asks_for_targeted_verification_of_an_error_logged_after_the_last_verdict_and_not_of_one_logged_before_it()
 {
    let verified_at = sb_rt::date_now() - 5_000.0;
    let with_log = |logged_at: f64| {
        let mut state = verification(
            &["Assets/Scripts/WindmillController.cs"],
            Some(true),
            Some(verified_at),
        );
        state.pending_files.clear();
        let mut meta = Object::new();
        meta.insert("chatId", "chat-unmeasured");
        pipeline(
            "Add the windmill and its sprite",
            "Added the windmill controller and its sprite; the project compiles. Done.",
            vec![
                step(
                    "file_write",
                    true,
                    "wrote Assets/Scripts/WindmillController.cs",
                    verified_at - 1_000.0,
                ),
                step("unity_verify_change", true, "compile green", verified_at),
                step(
                    "unity_generate_sprite",
                    true,
                    "generated Assets/Art/Windmill.png",
                    verified_at + 500.0,
                ),
            ],
            &state,
            &[ReviewLogEntry {
                timestamp: to_iso_string(logged_at).unwrap(),
                timestamp_ms: None,
                level: "error".to_owned(),
                message: js("NullReferenceException in WindmillController.Update"),
                meta: Some(meta),
            }],
            verified_at - 10_000.0,
        )
    };

    let after = with_log(verified_at + 1_000.0);
    assert_eq!(after.initial_decision, VerifierPipelineDecision::Continue);
    assert!(gate(&after).contains("TARGETED VERIFICATION REQUIRED"));

    let before = with_log(verified_at - 500.0);
    assert!(!gate(&before).contains("TARGETED VERIFICATION REQUIRED"));
}

fn build_settings_read_only(name: &str) -> Option<bool> {
    (name == "unity_build_settings").then_some(false)
}

#[test]
fn is_neutral_whatever_its_registry_metadata_says_so_reading_beside_it_is_still_a_streak() {
    assert_eq!(
        stall_class_of("unity_build_settings", Some(false)),
        StallClass::Neutral
    );
    assert_eq!(
        stall_class_of("unity_build_settings", None),
        StallClass::Neutral
    );
    let mut tracker = ControlLoopTracker::new(ControlLoopConfig {
        stale_analysis_threshold: Some(100.0),
        tool_metadata: Some(Box::new(build_settings_read_only)),
        ..ControlLoopConfig::default()
    });
    for i in 0..6 {
        let read = js(&format!("file_read:{{\"path\":\"a{i}\"}}"));
        tracker.mark_tool_execution(Some("file_read"), Some(&read), None);
        tracker.mark_tool_execution(
            Some("unity_build_settings"),
            Some(&js(r#"unity_build_settings:{"action":"get"}"#)),
            Some(&js("ok:StandaloneOSX")),
        );
    }
    assert_eq!(tracker.get_consecutive_read_only_tool_calls(), 6);
    assert!(!tracker.had_mutations_since_last_reset());
}

#[test]
fn keeps_the_inspections_reading_and_the_checks_neutral() {
    for tool in [
        "unity_console_read",
        "unity_test_results",
        "unity_test_list",
        "csharp_symbol_search",
    ] {
        assert_eq!(
            stall_class_of(tool, Some(true)),
            StallClass::Reading,
            "{tool}"
        );
    }
    for tool in ["unity_compile_status", "unity_verify_change", "dotnet_test"] {
        assert_eq!(
            stall_class_of(tool, Some(false)),
            StallClass::Neutral,
            "{tool}"
        );
    }
}

/// A `shell_exec` result as the tool formats it: the echo, the footer, then stdout.
fn ran(command: &str, stdout: &str, exit_code: i32) -> ToolResult {
    let content = format!(
        "$ {command}\nExit code: {exit_code} | Duration: 2400ms\n\n--- stdout ---\n{stdout}"
    );
    with_meta(
        res("t", &content, exit_code != 0),
        "exitCode",
        f64::from(exit_code),
    )
}

// Real console output (dotnet SDK 10.0.400 with xunit, vitest 4.1.11), paths shortened.
const DOTNET_HEAD: &str = "  Determining projects to restore...\n  All projects are up-to-date for restore.\n  Game.Tests -> /work/Game.Tests/bin/Debug/net10.0/Game.Tests.dll\nTest run for /work/Game.Tests/bin/Debug/net10.0/Game.Tests.dll (.NETCoreApp,Version=v10.0)\nA total of 1 test files matched the specified pattern.";

fn no_match() -> String {
    format!(
        "{DOTNET_HEAD}\nNo test matches the given testcase filter `FullyQualifiedName~Nope` in /work/Game.Tests/bin/Debug/net10.0/Game.Tests.dll\n"
    )
}

fn no_tests() -> String {
    format!(
        "{DOTNET_HEAD}\nNo test is available in /work/Game.Tests/bin/Debug/net10.0/Game.Tests.dll. Make sure that test discoverer & executors are registered and platform & framework version settings are appropriate and try again.\n"
    )
}

const VITEST_ALL_FILTERED: &str = "\n RUN  v4.1.11 /work\n\n\n Test Files  1 skipped (1)\n      Tests  21 skipped (21)\n   Start at  19:14:54\n   Duration  637ms (transform 275ms, setup 35ms, import 309ms, tests 0ms, environment 0ms)\n";
const VITEST_NO_FILES: &str = "\n RUN  v4.1.11 /work\n\nNo test files found, exiting with code 0\n\nfilter: src/zzz\ninclude: src/**/*.test.ts\n";
const WINDMILL: &str = "Game.Tests/WindmillTests.cs";

#[test]
fn keeps_the_written_tests_and_the_compile_owed_after_a_shell_run_that_executed_nothing() {
    let (no_match, no_tests) = (no_match(), no_tests());
    for (command, stdout) in [
        (
            "dotnet test --filter FullyQualifiedName~Nope",
            no_match.as_str(),
        ),
        (
            "dotnet test --no-build --filter FullyQualifiedName~Nope",
            &no_match,
        ),
        ("dotnet test Game.Tests", &no_tests),
        ("npx vitest run -t nomatch", VITEST_ALL_FILTERED),
        ("npx vitest run src/zzz --passWithNoTests", VITEST_NO_FILES),
    ] {
        let mut v = wrote(&[WINDMILL]);
        shell(&mut v, command, &ran(command, stdout, 0));
        assert!(v.needs_verification(), "{command}");
        assert_eq!(build_ok(&v), None, "{command}");
        assert_eq!(v.get_state().last_verification_at, None, "{command}");
        let said = prompt(&mut v);
        assert!(said.contains("[TESTS NOT RUN]"), "{command}");
        assert!(said.contains("NOT MEASURED"), "{command}");
        assert!(!said.contains("[TESTS FAILING]"), "{command}");
    }
}

#[test]
fn still_settles_on_a_run_where_some_project_ran_tests_and_passed() {
    // A filter across a solution: one project matched it, the other did not.
    let mut v = wrote(&[WINDMILL]);
    let command = "dotnet test Windmill.slnx --filter FullyQualifiedName~TurnsSails";
    let stdout = format!(
        "{}\nPassed!  - Failed:     0, Passed:     1, Skipped:     0, Total:     1, Duration: 10 ms - Game.Tests.dll (net10.0)",
        no_match().replace("Game.Tests", "Empty.Tests")
    );
    shell(&mut v, command, &ran(command, &stdout, 0));
    assert!(!v.needs_verification());
    assert_eq!(build_ok(&v), Some(true));

    let mut vitest = wrote(&["src/thing.test.ts"]);
    let stdout = " Test Files  1 passed | 1 skipped (2)\n      Tests  3 passed | 21 skipped (24)\n";
    shell(
        &mut vitest,
        "npx vitest run",
        &ran("npx vitest run", stdout, 0),
    );
    assert!(!vitest.needs_verification());
}

#[test]
fn keeps_a_red_red_beside_a_project_that_ran_nothing_masked_exit_or_not() {
    let failed = "Failed!  - Failed:     1, Passed:     2, Skipped:     0, Total:     3, Duration: 12 ms - Game.Tests.dll (net10.0)";
    let stdout = format!("{}\n{failed}", no_tests());
    for (command, exit_code) in [("dotnet test", 1), ("dotnet test 2>&1 | tail -20", 0)] {
        let mut v = wrote(&[WINDMILL]);
        shell(&mut v, command, &ran(command, &stdout, exit_code));
        assert_eq!(build_ok(&v), Some(false), "{command}");
        let said = prompt(&mut v);
        assert!(said.contains("[TESTS FAILING]"), "{command}");
        if exit_code != 0 {
            assert!(!said.contains("NOT MEASURED"), "{command}");
        }
    }
}
