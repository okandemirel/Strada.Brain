//! Helpers shared by the self-verification test binaries.
#![allow(dead_code, clippy::unwrap_used)]

use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_js::JsString;
use sb_js::json::{Object, Value, parse};
use sb_verify::agents::autonomy::self_verification::{SelfVerification, VerificationState};

pub fn obj(json: &str) -> Object {
    parse(json).unwrap().as_object().unwrap().clone()
}

pub fn res(id: &str, content: &str, is_error: bool) -> ToolResult {
    ToolResult {
        tool_call_id: id.to_owned(),
        content: content.into(),
        is_error: Some(is_error),
        metadata: None,
    }
}

pub fn with_meta(mut result: ToolResult, key: &str, value: impl Into<Value>) -> ToolResult {
    let mut metadata = Object::new();
    metadata.insert(key, value.into());
    result.metadata = Some(metadata);
    result
}

pub fn string_input(key: &str, value: &str) -> Object {
    let mut input = Object::new();
    input.insert(key, value);
    input
}

pub fn track(sv: &mut SelfVerification, tool: &str, input: &Object, result: &ToolResult) {
    sv.track(tool, input, result).unwrap();
}

/// A tool call with no input that succeeded.
pub fn ran(sv: &mut SelfVerification, tool: &str, id: &str, content: &str) {
    track(sv, tool, &Object::new(), &res(id, content, false));
}

pub fn write_file(sv: &mut SelfVerification, id: &str, path: &str) {
    track(
        sv,
        "file_write",
        &string_input("path", path),
        &res(id, "written", false),
    );
}

pub fn shell(sv: &mut SelfVerification, id: &str, command: &str, content: &str) {
    track(
        sv,
        "shell_exec",
        &string_input("command", command),
        &res(id, content, false),
    );
}

pub fn prompt(sv: &mut SelfVerification) -> String {
    sv.get_prompt().unwrap().to_string_lossy()
}

pub fn state(sv: &SelfVerification) -> VerificationState {
    sv.get_state()
}

pub fn has(paths: &[String], path: &str) -> bool {
    paths.iter().any(|p| p == path)
}

pub fn first_error(sv: &SelfVerification) -> JsString {
    state(sv).unity_console_errors[0].clone()
}
