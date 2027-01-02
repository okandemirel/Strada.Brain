//! `agent-core/engine/phase-write-access.test.ts`. Its tripwire reads the TypeScript sources of
//! later units' files.

use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::providers::provider_core_interface::ToolCall;
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_kernel::agent_core::engine::phase_write_access::*;

fn call(id: &str, name: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: name.to_owned().into(),
        input: Default::default(),
        provider_metadata: None,
    }
}

fn refuses_writes(name: &str, phase: AgentPhase) -> bool {
    name == "file_write" && phase != AgentPhase::Executing
}

fn ids(calls: &[ToolCall]) -> Vec<sb_js::json::Value> {
    calls.iter().map(|c| c.id.clone()).collect()
}

#[test]
fn keeps_the_models_order_runs_what_the_phase_allows_and_answers_each_refused_call() {
    let made = [
        call("r1", "file_read"),
        call("w1", "file_write"),
        call("r2", "file_read"),
    ];
    let split = split_calls_by_phase(&made, AgentPhase::Planning, &refuses_writes);
    assert_eq!(
        ids(&split.as_made),
        ["r1", "w1", "r2"].map(sb_js::json::Value::from)
    );
    assert_eq!(
        ids(&split.runnable),
        ["r1", "r2"].map(sb_js::json::Value::from)
    );
    assert_eq!(split.refusals.len(), 1);
    let refusal: Option<&ToolResult> = split.refusal(&"w1".into());
    let refusal = refusal.map(|r| (r.tool_call_id.clone(), r.content.clone(), r.is_error));
    assert_eq!(
        refusal,
        Some((
            "w1".into(),
            phase_write_refusal(AgentPhase::Planning).as_str().into(),
            Some(true)
        ))
    );
}

#[test]
fn refuses_nothing_in_a_phase_that_writes_and_all_calls_run_refuses_nothing() {
    let made = [call("w1", "file_write")];
    let split = split_calls_by_phase(&made, AgentPhase::Executing, &refuses_writes);
    assert_eq!(ids(&split.runnable), ["w1"].map(sb_js::json::Value::from));
    assert!(split.refusals.is_empty());
    let all = all_calls_run(&made);
    assert_eq!(ids(&all.as_made), ["w1"].map(sb_js::json::Value::from));
    assert_eq!(ids(&all.runnable), ["w1"].map(sb_js::json::Value::from));
    assert!(all.refusals.is_empty());
}

#[test]
fn names_the_tools_that_run_now() {
    let names = ["file_read".to_owned(), "file_write".to_owned()];
    assert_eq!(
        tool_names_runnable_in(&names, AgentPhase::Reflecting, &refuses_writes),
        ["file_read"]
    );
    assert_eq!(
        tool_names_runnable_in(&names, AgentPhase::Executing, &refuses_writes),
        names
    );
}
