//! `null` handed to a read-only tool that starts a program, replayed against the original's own
//! tools (`fixtures/sb-agent/W8-AGT3/third-follow-up.ts`). The tool here is a mock under the
//! original's name: it must run exactly where the original's started a program.

#![allow(clippy::unwrap_used)]

mod ag2_gates_support;
mod common;

use std::path::Path;
use std::rc::Rc;

use ag2_gates_support::{Mock, call, content, execute, host_with, mode, run};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::Value;
use sb_replay::{Case, Outcome, TempDir};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionMode;

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap()
        .to_string_lossy()
}

#[test]
fn a_read_only_tool_starts_nothing_where_the_originals_refused_the_input() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W8-AGT3/third-follow-up.json");
    let cases: Vec<Case> = sb_replay::load_here(&fixture)
        .unwrap()
        .into_iter()
        .filter(|c| c.op == "call")
        .collect();
    // Six tools, two modes, `null` and `{}`.
    assert_eq!(cases.len(), 24);
    run(async move {
        let dir = TempDir::new().unwrap();
        let mut differ = Vec::new();
        for case in &cases {
            let Outcome::Ok(expected) = &case.expect else {
                panic!("{}: {:?}", case.name, case.expect);
            };
            let (name, mode_name) = (text(&case.input, "name"), text(&case.input, "mode"));
            let input = case.input.get("input").cloned().unwrap();
            let started = !matches!(expected.get("started"), Some(Value::Array(a)) if a.is_empty());
            let tool = Mock::declared(&name, true);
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
                vec![call("tc1", &name, input)],
                mode(mode_of),
            )
            .await;
            if tool.calls() != usize::from(started) {
                differ.push(format!("{}: ran {}", case.name, tool.calls()));
            } else if !started && content(&results[0]) != text(expected, "content") {
                differ.push(format!("{}: {:?}", case.name, content(&results[0])));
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
