//! `src/agents/autonomy/other-tree-label.test.ts`: the label a leased run's bridge answer
//! carries, spelled out rather than imported.

mod self_verification_common;

use sb_js::json::Object;
use sb_verify::agents::autonomy::executed_tools::{ExecutedToolCall, expand_executed_tool_calls};
use self_verification_common::res;

const LABEL: &str = "[Answered by the Unity Editor on another copy of the project (/work/harbor)]";
const ANSWER: &str = r#"{"status":"passed","compile":"ok"}"#;

fn calls(content: &str) -> Vec<ExecutedToolCall> {
    let mut result = res("t", content, false);
    result.is_error = None;
    expand_executed_tool_calls("unity_compile_wait", &Object::new(), &result)
}

#[test]
fn is_not_counted_as_a_call_that_verified_this_run_s_tree() {
    assert_eq!(calls(&format!("{LABEL}\n{ANSWER}")), []);
}

#[test]
fn is_counted_when_it_carries_no_such_label() {
    assert_eq!(calls(ANSWER).len(), 1);
}
