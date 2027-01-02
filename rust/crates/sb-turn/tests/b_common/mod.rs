//! What this part's tests share: one call put through the tool loop, with every tracker the
//! test does not watch standing in as nothing.

#![allow(dead_code, clippy::unwrap_used)]

use sb_contracts::AppError;
use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_contracts::agents::supervisor::supervisor_types::WorkerRunResult;
use sb_js::JsString;
use sb_js::json::{Object, parse_js};
use sb_turn::agents::orchestrator_tool_execution::{
    BatchJournal, Conforming, PlanTracking, Recovering, ToolTrackingParams, Verifying,
    track_and_record_tool_results,
};
use sb_verify::agents::autonomy::error_recovery::ErrorAnalysis;
use sb_verify::agents::autonomy::execution_journal::ToolBatch;

pub struct Nothing;

impl PlanTracking for Nothing {
    fn track_tool_call(&mut self, _: &str, _: bool, _: &Object, _: &JsString, _: Option<&Object>) {}
    fn record_error(&mut self, _: JsString) {}
}

impl Verifying for Nothing {
    fn track(&mut self, _: &str, _: &Object, _: &ToolResult) -> Result<(), AppError> {
        Ok(())
    }
    fn ingest_worker_result(&mut self, _: &WorkerRunResult) {}
}

impl Conforming for Nothing {
    fn track_tool_call(
        &mut self,
        _: &str,
        _: &Object,
        _: bool,
        _: &JsString,
        _: Option<&Object>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

impl Recovering for Nothing {
    fn analyze(&mut self, _: &str, _: &ToolResult) -> Result<Option<ErrorAnalysis>, AppError> {
        Ok(None)
    }
}

impl BatchJournal for Nothing {
    fn record_tool_batch(&mut self, _: &ToolBatch<'_>) {}
}

/// A JSON object from its text.
pub fn object(json: &str) -> Object {
    let value = parse_js(&JsString::from(json)).unwrap();
    value.as_object().unwrap().clone()
}

/// One successful call through the tool loop, watched by `planner` and `guard`.
pub fn run_call(
    planner: &mut dyn PlanTracking,
    guard: &mut dyn Conforming,
    id: &str,
    name: &str,
    input: Object,
    content: &str,
    metadata: Option<Object>,
) {
    let calls = [ToolCall {
        id: id.into(),
        name: name.to_owned().into(),
        input: input.into(),
        provider_metadata: None,
    }];
    let mut results = [ToolResult {
        tool_call_id: id.into(),
        content: JsString::from(content),
        is_error: Some(false),
        metadata,
    }];
    track_and_record_tool_results(ToolTrackingParams {
        chat_id: "c",
        tool_calls: &calls,
        tool_results: &mut results,
        task_planner: planner,
        self_verification: &mut Nothing,
        strada_conformance: guard,
        error_recovery: &mut Nothing,
        execution_journal: &mut Nothing,
        agent_phase: AgentPhase::Executing,
        provider_name: "test",
        model_id: None,
        emit_tool_result: &|_, _, _, _| Ok(()),
        worker_collector: None,
        workspace_id: None,
    })
    .unwrap();
}
