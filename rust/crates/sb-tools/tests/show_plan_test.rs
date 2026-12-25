//! `src/agents/tools/show-plan.test.ts`

#![allow(clippy::unwrap_used)]

mod common;
mod misc_support;

use common::{array, text};
use misc_support::{Reply, call, context, project};
use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolContext};
use sb_js::json::Value;
use sb_tools::agents::tools::show_plan::ShowPlanTool;

fn show(input: Vec<(&'static str, Value)>, chat_id: Option<&str>) -> Reply {
    let (_dir, root) = project();
    let context = ToolContext {
        chat_id: chat_id.map(str::to_owned),
        ..context(&root)
    };
    sb_rt::run(async move { call(&ShowPlanTool, input, context).await }).unwrap()
}

fn steps(list: &[&str]) -> Value {
    array(list.iter().map(text).collect())
}

fn plan(summary: &str, list: &[&str]) -> Vec<(&'static str, Value)> {
    vec![("summary", text(summary)), ("steps", steps(list))]
}

#[test]
fn has_correct_name_and_schema() {
    assert_eq!(ShowPlanTool.name(), "show_plan");
    let schema = Value::Object(ShowPlanTool.input_schema());
    let required = common::items(&schema, "required");
    assert!(required.contains(&text("summary")));
    assert!(required.contains(&text("steps")));
}

#[test]
fn returns_an_internal_review_result_instead_of_waiting_for_approval() {
    let result = show(
        plan("Create combat module", &["Analyze", "Create", "Build"]),
        Some("test-chat"),
    );
    assert!(
        result
            .content
            .contains("Plan surfaced for Strada's internal review")
    );
    assert!(
        result
            .content
            .contains("Proceed without waiting for user approval")
    );
    assert_eq!(result.is_error, None);
}

#[test]
fn shows_reasoning_in_plan() {
    let mut input = plan("Plan", &["Step 1"]);
    input.push(("reasoning", text("Because X")));
    let result = show(input, Some("c"));
    assert!(result.content.contains("Because X"));
}

#[test]
fn shows_numbered_steps_in_plan() {
    let result = show(plan("Plan", &["First", "Second", "Third"]), Some("c"));
    assert!(result.content.contains("1. First"));
    assert!(result.content.contains("2. Second"));
    assert!(result.content.contains("3. Third"));
}

#[test]
fn returns_error_when_summary_is_empty() {
    let result = show(plan("", &["a"]), None);
    assert!(result.failed());
    assert!(result.content.contains("Error"));
}

#[test]
fn returns_error_when_steps_are_empty() {
    let result = show(plan("Plan", &[]), None);
    assert!(result.failed());
    assert!(result.content.contains("Error"));
}

#[test]
fn returns_error_when_steps_are_missing() {
    let result = show(vec![("summary", text("Plan"))], None);
    assert!(result.failed());
    assert!(result.content.contains("Error"));
}

#[test]
fn reports_plural_step_count_in_the_internal_review_message() {
    let result = show(plan("Plan", &["A", "B", "C"]), Some("c"));
    assert!(result.content.contains("3 steps"));
}

#[test]
fn uses_singular_step_for_a_single_step_plan() {
    let result = show(plan("Plan", &["Only step"]), Some("c"));
    assert!(result.content.contains("1 step"));
}
