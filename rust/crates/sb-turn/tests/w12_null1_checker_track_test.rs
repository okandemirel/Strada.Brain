//! W12-NULL1, checker: a call with missing arguments, `null`, a list or a scalar: what the real
//! trackers throw and the step the planner keeps, replayed against the original
//! (`fixtures/sb-agent/W12-NULL1/checker/no-input.ts`).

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
use sb_verify::agents::autonomy::task_planner::{StartTaskParams, TaskPlanner};

/// The call's arguments; the recorder writes missing ones as an object of its own.
fn input_of(case: &Case) -> Value {
    let input = case.input.get("input").cloned().unwrap();
    match input.get("$js") {
        Some(_) => Value::Undefined,
        None => input,
    }
}

fn tracked(case: &Case) -> Value {
    let name = case.input.get("name").and_then(Value::as_str).unwrap();
    let calls = [ToolCall {
        id: "tc".into(),
        name: name.to_string_lossy().into(),
        input: input_of(case),
        provider_metadata: None,
    }];
    let mut results = [ToolResult {
        tool_call_id: "tc".into(),
        content: "ran".into(),
        is_error: Some(case.input.get("isError") == Some(&Value::Bool(true))),
        metadata: None,
    }];
    let deps = StradaDepsStatus {
        core_installed: true,
        ..StradaDepsStatus::default()
    };
    let mut planner = TaskPlanner::new(Default::default());
    planner
        .start_task(StartTaskParams {
            session_id: "s".to_owned(),
            chat_id: None,
            user_id: None,
            project_id: None,
            task_description: "t".into(),
            learning_pipeline: None,
        })
        .unwrap();
    let emitted = std::rc::Rc::new(Cell::new(0_u8));
    let count = emitted.clone();
    let outcome = track_and_record_tool_results(ToolTrackingParams {
        chat_id: "c",
        tool_calls: &calls,
        tool_results: &mut results,
        task_planner: &mut planner,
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
    let steps = planner.get_trajectory_steps().iter();
    out.insert(
        "steps",
        Value::Array(steps.map(|s| Value::Object(s.input.clone())).collect()),
    );
    Value::Object(out)
}

#[test]
fn a_call_without_an_object_is_tracked_as_the_original_tracks_it() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/checker/no-input.json");
    let mut cases = sb_replay::load_here(&fixture).unwrap();
    cases.retain(|c| c.op == "track");
    assert_eq!(cases.len(), 120);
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
