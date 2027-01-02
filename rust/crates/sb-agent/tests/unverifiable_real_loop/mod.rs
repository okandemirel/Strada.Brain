//! The loop and `file_write` themselves: a write is what `FileWriteTool` does and answers, and the
//! step is the one `record_step_results_and_check_reflection` records for it.

use sb_contracts::agents::agent_state::{StepResult, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolContext};
use sb_js::json::{Object, Value};
use sb_tools::agents::tools::file_write::FileWriteTool;
use sb_turn::agents::orchestrator_loop_utils::record_step_results_and_check_reflection;

fn write(root: &str, input: Object) -> (sb_js::JsString, bool) {
    let context = ToolContext {
        project_path: root.to_owned(),
        working_directory: root.to_owned(),
        ..ToolContext::default()
    };
    let answered = sb_rt::run(async move { FileWriteTool.execute(input, context).await })
        .unwrap()
        .unwrap();
    (answered.content, answered.is_error == Some(true))
}

/// A call as the cases hand it over: tool, path, what it reported, what `file_write` writes.
type Made<'a> = (&'a str, &'a str, Option<(&'a str, bool)>, &'a str);

pub fn steps(calls: &[Made], root: &str) -> Vec<StepResult> {
    let mut state = create_initial_state("task".into());
    for (index, &(tool, path, reported, file_content)) in calls.iter().enumerate() {
        let mut input = Object::new();
        match tool {
            "shell_exec" => input.insert("command", path),
            "file_write" => {
                input.insert("path", path);
                input.insert("content", file_content)
            }
            _ => input.insert("path", path),
        };
        let (content, is_error) = match reported {
            Some((content, is_error)) => (content.into(), is_error),
            None => match tool {
                "file_write" => write(root, input.clone()),
                "dotnet_test" => (
                    "Passed! - Failed: 0, Passed: 3, Skipped: 0, Total: 3".into(),
                    false,
                ),
                "shell_exec" => (
                    "$ npm test\n> vitest run\n Test Files  1 passed (1)\n      Tests  3 passed (3)"
                        .into(),
                    false,
                ),
                _ => (format!("Read {path}").into(), false),
            },
        };
        let id = format!("tc-{index}");
        let call = ToolCall {
            id: id.as_str().into(),
            name: tool.into(),
            input: Value::Object(input),
            provider_metadata: None,
        };
        let result = ToolResult {
            tool_call_id: Value::from(id.as_str()),
            content,
            is_error: Some(is_error),
            metadata: None,
        };
        state = record_step_results_and_check_reflection(&state, &[call], &[result], 100.0)
            .unwrap()
            .agent_state;
    }
    // The cases place their log entries against these times.
    let mut steps = state.step_results;
    for (index, step) in steps.iter_mut().enumerate() {
        step.timestamp = 2_000.0 + index as f64;
    }
    steps
}
