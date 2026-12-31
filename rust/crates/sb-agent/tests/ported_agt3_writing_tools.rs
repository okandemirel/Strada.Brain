//! `null`, a list or a scalar handed to a writing tool, replayed against the original's own
//! tools (`fixtures/sb-agent/W8-AGT3/second-follow-up.ts`). The tool here is a mock under the
//! original's name: it must not run where the original's refused, and the call must answer
//! as it did.

#![allow(clippy::unwrap_used)]

mod ag2_gates_support;
mod common;

use std::path::Path;
use std::rc::Rc;

use ag2_gates_support::{Mock, call, content, execute, host_with, mode, run};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::Value;
use sb_replay::{Case, Outcome, TempDir};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionMode;

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap()
        .to_string_lossy()
}

#[test]
fn a_writing_tool_is_not_run_where_the_originals_refused_the_input() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W8-AGT3/second-follow-up.json");
    let cases: Vec<Case> = sb_replay::load_here(&fixture)
        .unwrap()
        .into_iter()
        .filter(|c| c.op == "call")
        .collect();
    assert_eq!(cases.len(), 240);
    run(async move {
        let dir = TempDir::new().unwrap();
        let mut differ = Vec::new();
        for case in &cases {
            let Outcome::Ok(expected) = &case.expect else {
                panic!("{}: {:?}", case.name, case.expect);
            };
            let (name, mode_name) = (text(&case.input, "name"), text(&case.input, "mode"));
            let input = case.input.get("input").cloned().unwrap();
            let tool = Mock::declared(&name, false);
            let host = host_with(vec![tool.clone() as Rc<dyn ITool>], &dir.path(), |o| {
                o.require_confirmation = true;
            });
            let mode_of = match mode_name.as_str() {
                "background" => ToolExecutionMode::Background,
                _ => ToolExecutionMode::Interactive,
            };
            let results = execute(
                &host.orch,
                "chat1",
                vec![call("tc1", &name, input.clone())],
                mode(mode_of),
            )
            .await;
            let got = content(&results[0]);
            let said = text(expected, "content");
            // The note writer reads nothing before it has a vault registry; none is attached.
            let reads = name != "vault_write_note" && input == Value::Null;
            if reads {
                if got != said || tool.calls() != 0 {
                    differ.push(format!(
                        "{}: {said:?} / {got:?}, ran {}",
                        case.name,
                        tool.calls()
                    ));
                }
            } else if tool.calls() == 0 && got != said {
                // What stops short of the tool here answers as the original did.
                differ.push(format!("{}: {said:?} / {got:?}, not run", case.name));
            }
        }
        assert!(
            differ.is_empty(),
            "{} differ:\n{}",
            differ.len(),
            differ.join("\n")
        );
    });
}

/// The note writer reads its input once it has a vault registry; and in a read-only run the
/// refusal of the write comes first.
#[test]
fn a_vault_registry_and_read_only_mode_are_answered_first() {
    run(async move {
        let dir = TempDir::new().unwrap();
        let tool = Mock::declared("vault_write_note", false);
        let host = host_with(vec![tool.clone() as Rc<dyn ITool>], &dir.path(), |o| {
            o.vault_registry = Some(VaultRegistry::new());
        });
        let results = execute(
            &host.orch,
            "chat1",
            vec![call("tc1", "vault_write_note", Value::Null)],
            mode(ToolExecutionMode::Background),
        )
        .await;
        assert_eq!(
            content(&results[0]),
            "Tool execution failed: Cannot read properties of null (reading 'path')"
        );
        assert_eq!(tool.calls(), 0);

        let tool = Mock::declared("git_push", false);
        let host = host_with(vec![tool.clone() as Rc<dyn ITool>], &dir.path(), |o| {
            o.read_only = true;
        });
        let results = execute(
            &host.orch,
            "chat1",
            vec![call("tc1", "git_push", Value::Null)],
            mode(ToolExecutionMode::Background),
        )
        .await;
        let said = content(&results[0]);
        assert!(!said.contains("Cannot read properties"), "{said}");
        assert_eq!(tool.calls(), 0);
    });
}
