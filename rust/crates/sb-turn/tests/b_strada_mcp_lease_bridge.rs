//! The case of `src/core/strada-mcp-lease-bridge.test.ts` that waited for the result
//! sanitizer. The bridge's labelled answer is written out here.

#![allow(clippy::unwrap_used)]

use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_turn::agents::orchestrator_runtime_utils::{
    ResultNotes, model_facing_result, sanitize_tool_result,
};
use sb_values::agents::autonomy::constants::OTHER_TREE_NOTE_PREFIX;

#[test]
fn still_leads_with_its_label_once_sanitized_alone_and_inside_a_batch() {
    let answer = format!(
        "{OTHER_TREE_NOTE_PREFIX} (/tmp/harbor-real); this run's own edits are not in it. unity_verify_change measures this run's copy.]\nCompiled with 0 errors"
    );
    let alone = sanitize_tool_result(
        &JsString::from(answer.as_str()),
        None,
        Some("unity_compile_wait"),
    )
    .unwrap();
    assert!(alone.to_string_lossy().starts_with(OTHER_TREE_NOTE_PREFIX));

    let mut entry = Object::new();
    entry.insert("tool", Value::from("unity_compile_wait"));
    entry.insert("success", Value::Bool(true));
    entry.insert("content", Value::from(answer.as_str()));
    let mut document = Object::new();
    document.insert("results", Value::Array(vec![Value::Object(entry)]));
    let batch = model_facing_result(
        &"b".into(),
        "batch_execute",
        &ToolExecutionResult {
            content: JsString::from(stringify(&Value::Object(document)).unwrap().as_str()),
            is_error: None,
            metadata: None,
        },
        &ResultNotes::default(),
    )
    .unwrap();
    let outcomes = batch.metadata.unwrap();
    let Some(Value::Array(outcomes)) = outcomes.get("batchOutcomes") else {
        panic!("no batch outcomes");
    };
    let output = outcomes[0]
        .as_object()
        .and_then(|o| o.get("output"))
        .and_then(Value::as_str)
        .unwrap();
    assert!(output.to_string_lossy().starts_with(OTHER_TREE_NOTE_PREFIX));
}
