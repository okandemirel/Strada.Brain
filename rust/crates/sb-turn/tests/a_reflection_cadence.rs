//! `src/agents/reflection-cadence.test.ts`: when a step's results call for a reflection.

#![allow(clippy::unwrap_used)]

use sb_contracts::agents::agent_state::{AgentPhase, AgentState, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_turn::agents::orchestrator_loop_utils::*;

const REFLECT_INTERVAL: f64 = 3.0;

fn state() -> AgentState {
    let mut state = create_initial_state("".into());
    state.phase = AgentPhase::Executing;
    state.plan = Some("wire the greenhouse irrigation schedule".into());
    state.consequential_step_count = None;
    state
}

fn ok() -> (&'static str, bool) {
    ("done", false)
}

fn failed(content: &'static str) -> (&'static str, bool) {
    (content, true)
}

fn run(
    tools: &[&str],
    results: &[(&str, bool)],
    agent_state: &AgentState,
) -> RecordStepResultsResult {
    let calls: Vec<ToolCall> = tools
        .iter()
        .map(|name| ToolCall {
            id: (*name).into(),
            name: (*name).to_owned().into(),
            input: Default::default(),
            provider_metadata: None,
        })
        .collect();
    let results: Vec<ToolResult> = results
        .iter()
        .map(|(content, is_error)| ToolResult {
            tool_call_id: String::new().into(),
            content: (*content).into(),
            is_error: is_error.then_some(true),
            metadata: None,
        })
        .collect();
    record_step_results_and_check_reflection(agent_state, &calls, &results, REFLECT_INTERVAL)
        .unwrap()
}

/// Runs one tool a time, all succeeding, and says whether each asked for a reflection.
fn one_by_one(tools: &[&str]) -> Vec<bool> {
    let mut s = state();
    tools
        .iter()
        .map(|tool| {
            let result = run(&[tool], &[ok()], &s);
            s = result.agent_state;
            result.should_reflect
        })
        .collect()
}

#[test]
fn does_not_reflect_on_a_single_failure_the_model_will_read_anyway() {
    let result = run(&["dotnet_build"], &[failed("no .csproj found")], &state());
    assert!(!result.should_reflect);
}

#[test]
fn reflects_once_the_failure_repeats() {
    let first = run(&["dotnet_build"], &[failed("boom")], &state());
    let second = run(&["dotnet_build"], &[failed("boom")], &first.agent_state);
    assert!(second.should_reflect);
}

#[test]
fn forgets_the_failure_once_a_step_succeeds() {
    let first = run(&["dotnet_build"], &[failed("boom")], &state());
    let recovered = run(&["file_write"], &[ok()], &first.agent_state);
    let later = run(&["file_read"], &[failed("boom")], &recovered.agent_state);
    assert!(!later.should_reflect);
}

#[test]
fn does_not_count_lookups_towards_it() {
    let tools = ["list_directory", "glob_search", "file_read"];
    for (tool, reflected) in tools.iter().zip(one_by_one(&tools)) {
        assert!(!reflected, "{tool} triggered a reflection");
    }
}

#[test]
fn counts_steps_that_changed_something() {
    let asked = one_by_one(&["file_write", "file_write", "file_write"]);
    assert_eq!(asked.last(), Some(&true), "three writes went unreflected");
}

#[test]
fn counts_verification_the_same_way() {
    let asked = one_by_one(&["unity_verify_change", "dotnet_build", "unity_test_run"]);
    assert_eq!(asked.last(), Some(&true));
}

#[test]
fn is_not_reset_by_lookups_in_between() {
    let asked = one_by_one(&[
        "file_write",
        "file_read",
        "file_write",
        "list_directory",
        "file_write",
    ]);
    assert_eq!(asked.last(), Some(&true));
}

#[test]
fn still_records_every_step_counted_or_not() {
    let result = run(&["list_directory", "file_write"], &[ok(), ok()], &state());
    assert_eq!(result.agent_state.step_results.len(), 2);
}

/// 120 batches of the same tools: the batches that asked for a reflection, and the state.
fn long_run(tools: &[&str]) -> (Vec<u32>, AgentState) {
    let mut s = state();
    let mut reflected_at = Vec::new();
    let results = vec![ok(); tools.len()];
    for batch in 1..=120 {
        s.phase = AgentPhase::Executing;
        let result = run(tools, &results, &s);
        if result.should_reflect {
            reflected_at.push(batch);
        }
        s = result.agent_state;
    }
    (reflected_at, s)
}

#[test]
fn keeps_the_cadence_going_after_the_window_saturates() {
    let (reflected_at, s) = long_run(&["file_write"]);
    assert_eq!(s.step_results.len(), 50, "the window cap changed");
    let after: Vec<u32> = reflected_at.into_iter().filter(|b| *b > 50).collect();
    assert_eq!(
        after,
        [
            51, 54, 57, 60, 63, 66, 69, 72, 75, 78, 81, 84, 87, 90, 93, 96, 99, 102, 105, 108, 111,
            114, 117, 120
        ]
    );
}

#[test]
fn counts_a_mixed_batch_the_same_before_and_after_saturation() {
    let (reflected_at, _) = long_run(&["file_write", "file_read"]);
    assert_eq!(reflected_at.iter().filter(|b| **b > 50).count(), 24);
}
