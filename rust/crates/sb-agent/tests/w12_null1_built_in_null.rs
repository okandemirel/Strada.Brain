//! W12-NULL1: `null` handed to every built-in tool and bundled skill, replayed against the
//! original's own tools (`fixtures/sb-agent/W12-NULL1/builtins.ts`). The tool here is a mock
//! under the original's name: it must not run where the original's threw, and the call must
//! answer with what it threw. Where the original's answered, the mock is reached.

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

fn cases(op: &str) -> Vec<Case> {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/builtins.json");
    sb_replay::load_here(&fixture)
        .unwrap()
        .into_iter()
        .filter(|c| c.op == op)
        .collect()
}

/// `null` to a mock under `name`: `None` when it ran, else what the call answered.
async fn answer(dir: &str, name: &str, vault: bool) -> Option<String> {
    // Declared read-only, so nothing asks before a write.
    let tool = Mock::declared(name, true);
    let host = host_with(vec![tool.clone() as Rc<dyn ITool>], dir, |o| {
        if vault {
            o.vault_registry = Some(VaultRegistry::new());
        }
    });
    let results = execute(
        &host.orch,
        "chat1",
        vec![call("tc1", name, Value::Null)],
        mode(ToolExecutionMode::Background),
    )
    .await;
    (tool.calls() == 0).then(|| content(&results[0]))
}

/// The original's expectation of a recorded case: what the call answers when it threw.
fn thrown(case: &Case) -> Option<String> {
    let Outcome::Ok(expected) = &case.expect else {
        panic!("{}: {:?}", case.name, case.expect);
    };
    expected
        .get("thrown")
        .map(|_| format!("Tool execution failed: {}", text(expected, "message")))
}

/// Tools that count the call before they read, and answer `null` themselves; their own crates
/// replay them.
const ANSWER_THEMSELVES: [&str; 2] = ["browser_automation", "learning_stats"];

#[test]
fn a_built_in_tool_is_not_run_where_the_originals_threw_on_null() {
    let cases: Vec<Case> = cases("execute")
        .into_iter()
        .filter(|c| c.input.get("input") == Some(&Value::Null))
        .collect();
    assert_eq!(cases.len(), 70);
    run(async move {
        let dir = TempDir::new().unwrap();
        let mut differ = Vec::new();
        for case in &cases {
            let name = text(&case.input, "name");
            if ANSWER_THEMSELVES.contains(&name.as_str()) {
                continue;
            }
            // The recording had a vault registry.
            let got = answer(&dir.path(), &name, true).await;
            let want = thrown(case);
            if got != want {
                differ.push(format!("{}: {want:?} / {got:?}", case.name));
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

/// With no vault registry, three vault tools say so before they read anything. The read-only
/// answers of the recording are not replayed: the orchestrator's guard answers such a call first.
#[test]
fn a_tool_that_answers_before_it_reads_is_reached() {
    let cases: Vec<Case> = cases("context")
        .into_iter()
        .filter(|c| text(&c.input, "context") == "no vault")
        .collect();
    assert_eq!(cases.len(), 70);
    run(async move {
        let dir = TempDir::new().unwrap();
        let mut differ = Vec::new();
        for case in &cases {
            let name = text(&case.input, "name");
            if ANSWER_THEMSELVES.contains(&name.as_str()) {
                continue;
            }
            let got = answer(&dir.path(), &name, false).await;
            let want = thrown(case);
            if got != want {
                differ.push(format!("{}: {want:?} / {got:?}", case.name));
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

/// A list or a scalar needs no row: only these answer one differently from `{}` in the original,
/// the first two past the write review, which refuses the call before them.
#[test]
fn lists_and_scalars_differ_from_an_empty_object_in_two_tools_only() {
    let differs = cases("differs");
    let Outcome::Ok(differs) = &differs[0].expect else {
        panic!("no list");
    };
    let mut names: Vec<String> = differs
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            let d = d.as_str().unwrap().to_string_lossy();
            d.split(' ').next().unwrap().to_owned()
        })
        .collect();
    names.dedup();
    // `strada_analyze_project` prints the time of the analysis.
    assert_eq!(names, ["file_edit", "file_write", "strada_analyze_project"]);
}
