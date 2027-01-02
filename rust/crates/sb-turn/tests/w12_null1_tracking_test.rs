//! W12-NULL1: a call with `null`, a list or a text for its arguments, tracked across the real
//! trackers and replayed against the original (`fixtures/sb-agent/W12-NULL1/tracking.ts`).

#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::path::Path;

use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_js::json::Value;
use sb_replay::{Case, Outcome, TempDir};
use sb_turn::agents::orchestrator_tool_execution::{
    ToolTrackingParams, track_and_record_tool_results,
};
use sb_verify::agents::autonomy::error_recovery::ErrorRecoveryEngine;
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::strada_conformance::{
    ConformanceGuardOptions, StradaConformanceGuard,
};
use sb_verify::agents::autonomy::task_planner::TaskPlanner;

fn tracked(case: &Case) -> Value {
    let name = case.input.get("name").and_then(Value::as_str).unwrap();
    let name = name.to_string_lossy();
    let input = case.input.get("input").cloned().unwrap();
    let failed = case.input.get("isError") == Some(&Value::Bool(true));
    let calls = [
        ToolCall {
            id: "tc0".into(),
            name: "file_read".to_owned().into(),
            input: sb_js::json::parse(r#"{"path":"a.cs"}"#).unwrap(),
            provider_metadata: None,
        },
        ToolCall {
            id: "tc1".into(),
            name: name.into(),
            input,
            provider_metadata: None,
        },
    ];
    let mut results = [
        ToolResult {
            tool_call_id: "tc0".into(),
            content: "one".into(),
            is_error: None,
            metadata: None,
        },
        ToolResult {
            tool_call_id: "tc1".into(),
            content: "ran".into(),
            is_error: Some(failed),
            metadata: None,
        },
    ];
    let deps = StradaDepsStatus {
        core_installed: true,
        ..StradaDepsStatus::default()
    };
    let emitted = std::rc::Rc::new(Cell::new(0_u8));
    let count = emitted.clone();
    let outcome = track_and_record_tool_results(ToolTrackingParams {
        chat_id: "c",
        tool_calls: &calls,
        tool_results: &mut results,
        task_planner: &mut TaskPlanner::new(Default::default()),
        self_verification: &mut SelfVerification::new(),
        strada_conformance: &mut StradaConformanceGuard::new(
            Some(deps),
            ConformanceGuardOptions::default(),
        ),
        error_recovery: &mut ErrorRecoveryEngine::new(),
        execution_journal: &mut ExecutionJournal::new(&"task".into()),
        agent_phase: AgentPhase::Executing,
        provider_name: "p",
        model_id: None,
        emit_tool_result: &move |_, _, _, _| {
            count.set(count.get() + 1);
            Ok(())
        },
        worker_collector: None,
        workspace_id: None,
    });
    let mut out = sb_js::json::Object::new();
    out.insert("emitted", f64::from(emitted.get()));
    if let Err(error) = outcome {
        out.insert("thrown", error.name.as_str());
        out.insert("message", error.message.as_str());
    }
    Value::Object(out)
}

#[test]
fn the_trackers_throw_on_null_where_the_originals_do() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/tracking.json");
    let cases = sb_replay::load_here(&fixture).unwrap();
    assert_eq!(cases.len(), 144);
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("error", &format!("{}/tracking.log", logs.path())).unwrap();
    sb_rt::run(async move {
        let mut differ = Vec::new();
        for case in &cases {
            let Outcome::Ok(expected) = &case.expect else {
                panic!("{}: {:?}", case.name, case.expect);
            };
            let got = tracked(case);
            if let Some(at) = sb_replay::first_difference(expected, &got) {
                differ.push(format!("{}: {at}", case.name));
            }
        }
        assert!(
            differ.is_empty(),
            "{} differ:\n{}",
            differ.len(),
            differ.join("\n")
        );
    })
    .unwrap();
}
