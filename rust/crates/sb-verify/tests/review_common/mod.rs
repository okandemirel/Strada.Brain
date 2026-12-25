//! Helpers shared by the W4-VER3 test binaries.
#![allow(dead_code, clippy::unwrap_used)]

use sb_contracts::agent_core::routing::routing_types::{TaskComplexity, TaskCriticality};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, StepResult, create_initial_state};
use sb_js::JsString;
use sb_verify::agents::autonomy::self_verification::VerificationState;
use sb_verify::agents::autonomy::verifier_pipeline::ReviewTask;

pub fn js(text: &str) -> JsString {
    text.into()
}

pub fn has(text: &JsString, part: &str) -> bool {
    text.to_string_lossy().contains(part)
}

pub fn step(tool: &str, success: bool, summary: &str, timestamp: f64) -> StepResult {
    StepResult {
        tool_name: tool.to_owned(),
        success,
        summary: js(summary),
        timestamp,
        error_category: None,
        input_signature: None,
        target_path: None,
        command: None,
    }
}

pub fn agent_state(task: &str, steps: Vec<StepResult>) -> AgentState {
    AgentState {
        phase: AgentPhase::Executing,
        step_results: steps,
        ..create_initial_state(js(task))
    }
}

pub fn review_task(
    kind: &str,
    complexity: TaskComplexity,
    criticality: TaskCriticality,
) -> ReviewTask {
    ReviewTask {
        r#type: kind.to_owned(),
        complexity,
        criticality,
    }
}

pub fn verification(
    touched: &[&str],
    build_ok: Option<bool>,
    at: Option<f64>,
) -> VerificationState {
    VerificationState {
        pending_files: Vec::new(),
        touched_files: touched.iter().map(|&t| t.to_owned()).collect(),
        has_compilable_changes: false,
        last_build_ok: build_ok,
        last_verification_at: at,
        unity_console_errors: Vec::new(),
        unity_error_resolution_attempts: 0,
        build_gate_exhausted: false,
    }
}
