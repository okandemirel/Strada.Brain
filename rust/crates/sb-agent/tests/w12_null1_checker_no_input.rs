//! W12-NULL1, checker: a call whose arguments are missing handed to every built-in tool and
//! bundled skill, and what the orchestrator emits for `undefined`, `null`, lists and scalars,
//! replayed against the original (`fixtures/sb-agent/W12-NULL1/checker/no-input.ts`).

#![allow(clippy::unwrap_used)]

mod ag2_gates_support;
mod common;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use ag2_gates_support::{Mock, call, content, execute, host_with, mode, run};
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, TempDir};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::{BusListener, Emit, Handled};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionMode;

fn cases(op: &str) -> Vec<Case> {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/checker/no-input.json");
    let mut cases = sb_replay::load_here(&fixture).unwrap();
    cases.retain(|c| c.op == op);
    cases
}

fn expected(case: &Case) -> &Value {
    let Outcome::Ok(expected) = &case.expect else {
        panic!("{}: {:?}", case.name, case.expect);
    };
    expected
}

fn is_true(case: &Case, key: &str) -> bool {
    case.input.get(key) == Some(&Value::Bool(true))
}

#[test]
fn a_built_in_tool_is_not_run_on_missing_arguments_where_the_originals_threw() {
    let cases = cases("built-in");
    assert_eq!(cases.len(), 138);
    run(async move {
        let dir = TempDir::new().unwrap();
        let mut differ = Vec::new();
        for case in &cases {
            let name = case.input.get("tool").and_then(Value::as_str).unwrap();
            let name = name.to_string_lossy();
            // They count the call first and answer for themselves, in their own crates.
            if ["browser_automation", "learning_stats"].contains(&name.as_str()) {
                continue;
            }
            let tool = Mock::declared(&name, true);
            let host = host_with(vec![tool.clone() as Rc<dyn ITool>], &dir.path(), |o| {
                if is_true(case, "vault") {
                    o.vault_registry = Some(VaultRegistry::new());
                }
            });
            let results = execute(
                &host.orch,
                "chat1",
                vec![call("tc1", &name, Value::Undefined)],
                mode(ToolExecutionMode::Background),
            )
            .await;
            let got = (tool.calls() == 0).then(|| content(&results[0]));
            let want = expected(case)
                .get("message")
                .map(|m| m.as_str().unwrap().to_string_lossy())
                .map(|m| format!("Tool execution failed: {m}"));
            if got != want {
                differ.push(format!("{}: {want:?} / {got:?}", case.name));
            }
        }
        assert!(differ.is_empty(), "{}", differ.join("\n"));
    });
}

/// The call's arguments; the recorder writes missing ones as an object of its own.
fn input_of(case: &Case) -> Value {
    let input = case.input.get("input").cloned().unwrap();
    match input.get("$js") {
        Some(_) => Value::Undefined,
        None => input,
    }
}

/// What was emitted, in order.
type Seen = Rc<RefCell<Vec<Value>>>;

/// The frames a shell call makes.
const SHOWN: [&str; 3] = [
    "monitor:agent_activity",
    "code:terminal_output",
    "workspace:mode_suggest",
];

struct Learns(Seen);

impl Emit<LearningEvent> for Learns {
    fn emit(&self, event: &LearningEvent) {
        if let LearningEvent::ToolResult(event) = event {
            let entry = vec!["tool:result".into(), event.input.clone()];
            self.0.borrow_mut().push(Value::Array(entry));
        }
    }
}

#[test]
fn the_call_is_emitted_as_the_model_made_it() {
    let cases = cases("emit");
    assert_eq!(cases.len(), 48);
    run(async move {
        let dir = TempDir::new().unwrap();
        let mut differ = Vec::new();
        for case in &cases {
            let seen = Seen::default();
            let learns: Rc<dyn Emit<LearningEvent>> = Rc::new(Learns(seen.clone()));
            let host = host_with(Vec::new(), &dir.path(), |o| {
                o.event_emitter = is_true(case, "learns").then_some(learns);
            });
            if is_true(case, "shows") {
                let bus = WorkspaceBus::new(|_| {}, sb_rt::date_now);
                for name in SHOWN {
                    let shown = seen.clone();
                    let listener: BusListener<WorkspaceEvent> = Rc::new(move |_| {
                        shown.borrow_mut().push(Value::Array(vec![name.into()]));
                        Handled::Done(Ok(()))
                    });
                    bus.on(name, &listener);
                }
                host.orch.set_workspace_bus(bus);
            }
            let name = case.input.get("name").and_then(Value::as_str).unwrap();
            let name = name.to_string_lossy();
            let ran = ToolResult {
                tool_call_id: "tc".into(),
                content: "ran".into(),
                is_error: None,
                metadata: None,
            };
            let made = call("tc", &name, input_of(case));
            let outcome = host.orch.emit_tool_result_for_tests("c", &made, &ran, None);
            let mut got = Object::new();
            got.insert("seen", Value::Array(seen.borrow().clone()));
            if let Err(error) = outcome {
                got.insert("thrown", error.name.as_str());
                got.insert("message", error.message.as_str());
            }
            if let Some(at) = sb_replay::first_difference(expected(case), &got.into()) {
                differ.push(format!("{}: {at}", case.name));
            }
        }
        assert!(differ.is_empty(), "{}", differ.join("\n"));
    });
}
