//! `src/agents/dynamic-tool-write-policy.test.ts`: the cases about `looksLikeWriteTool` alone.

#![allow(clippy::unwrap_used)]

use sb_js::json::Value;
use sb_verify::agents::autonomy::constants::looks_like_write_tool;

fn schema(properties: &str) -> Value {
    sb_js::json::parse(&format!(
        r#"{{"type":"object","properties":{{{properties}}}}}"#
    ))
    .unwrap()
}

#[test]
fn treats_the_measured_offender_as_a_write() {
    assert!(looks_like_write_tool("dynamic_write_minified_file", None));
}

#[test]
fn catches_mutation_verbs_wherever_they_sit_in_the_name() {
    for name in [
        "dynamic_file_write",
        "write_config",
        "create_module",
        "delete_stale_assets",
        "apply_patch",
        "run_shell_snippet",
    ] {
        assert!(
            looks_like_write_tool(name, None),
            "{name} read as read-only"
        );
    }
}

#[test]
fn catches_a_writer_whose_name_gives_nothing_away() {
    let tool = schema(r#""path":{"type":"string"},"content":{"type":"string"}"#);
    assert!(looks_like_write_tool("persist_asset", Some(&tool)));
}

#[test]
fn leaves_genuine_read_only_tools_alone() {
    let reader = schema(r#""path":{"type":"string"}"#);
    assert!(!looks_like_write_tool("dynamic_read_file", Some(&reader)));
    assert!(!looks_like_write_tool("lookup_symbol", None));
    assert!(!looks_like_write_tool("summarize_findings", None));
}

#[test]
fn does_not_call_a_payload_alone_a_write() {
    let analyser = schema(r#""content":{"type":"string"}"#);
    assert!(!looks_like_write_tool("classify_text", Some(&analyser)));
}

#[test]
fn copes_with_a_tool_that_declares_no_schema() {
    assert!(!looks_like_write_tool("mystery_tool", None));
}
