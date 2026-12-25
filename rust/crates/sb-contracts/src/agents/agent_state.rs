//! `agents/agent-state.ts`.

use sb_js::json::{Object, Value, stringify};
use sb_js::{DepthGuard, JsString};
use sha1::{Digest, Sha1};

use super::orchestrator_runtime_utils::StepErrorCategory;
use crate::ContractError;
use crate::str_union::str_union;

/// How deep a value may nest before JavaScript's stack gives out.
const MAX_DEPTH: usize = 3126;

str_union!(AgentPhase {
    Planning = "planning",
    Executing = "executing",
    Reflecting = "reflecting",
    Replanning = "replanning",
    Complete = "complete",
    Failed = "failed",
});

#[derive(Clone, Debug, PartialEq)]
pub struct StepResult {
    pub tool_name: String,
    pub success: bool,
    pub summary: JsString,
    pub timestamp: f64,
    pub error_category: Option<StepErrorCategory>,
    /// The call's input as a short digest ([`step_input_signature`]). Absent on states recorded
    /// before it existed.
    pub input_signature: Option<String>,
    /// The path the call names ([`step_target_path`]); absent when the input names none.
    pub target_path: Option<JsString>,
    /// The command a `shell_exec` call ran, read from its input.
    pub command: Option<JsString>,
}

/// The path a call's input names: `path`/`file`/`name`, or a rename's `new_path`.
pub fn step_target_path(input: Option<&Object>) -> Option<JsString> {
    let input = input?;
    ["path", "file", "name", "new_path"]
        .into_iter()
        .find_map(|key| match input.get(key) {
            Some(Value::String(s)) if !sb_js::trim_units(s.units()).is_empty() => Some(s.clone()),
            _ => None,
        })
}

fn canonical(value: &Value, depth: &mut DepthGuard) -> Result<Value, sb_js::JsError> {
    depth.enter(|depth| match value {
        Value::Array(items) => items
            .iter()
            .map(|item| canonical(item, depth))
            .collect::<Result<_, _>>()
            .map(Value::Array),
        Value::Object(object) => {
            let mut keys: Vec<&JsString> = object.keys().collect();
            keys.sort_by(|a, b| a.units().cmp(b.units()));
            let mut out = Object::new();
            for key in keys {
                if let Some(item) = object.get(key.clone()) {
                    out.insert(key.clone(), canonical(item, depth)?);
                }
            }
            Ok(Value::Object(out))
        }
        other => Ok(other.clone()),
    })?
}

/// Sorted-key JSON of a call's input, sha1, 16 hex: equal inputs give equal signatures whatever
/// their key order. `None` is `undefined`.
pub fn step_input_signature(input: Option<&Value>) -> Result<String, ContractError> {
    let input = match input {
        None | Some(Value::Undefined) => &Value::Null,
        Some(value) => value,
    };
    let text = stringify(&canonical(input, &mut DepthGuard::new(MAX_DEPTH))?)?;
    let digest = Sha1::digest(text.as_bytes());
    Ok(digest.iter().take(8).map(|b| format!("{b:02x}")).collect())
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentState {
    pub phase: AgentPhase,
    pub task_description: JsString,
    pub iteration: f64,
    pub plan: Option<JsString>,
    pub step_results: Vec<StepResult>,
    /// Monotonic count of mutation/verification steps this run has taken.
    pub consequential_step_count: Option<f64>,
    pub failed_approaches: Vec<JsString>,
    pub reflection_count: f64,
    pub last_reflection: Option<JsString>,
    pub consecutive_errors: f64,
    pub learned_insights: Vec<JsString>,
    /// Number of times reflection override has forced CONTINUE over DONE.
    pub reflection_override_count: f64,
    /// Set when loop detection has blocked this task.
    pub loop_detection_blocked: bool,
}

pub fn create_initial_state(task_description: JsString) -> AgentState {
    AgentState {
        phase: AgentPhase::Planning,
        task_description,
        iteration: 0.0,
        consequential_step_count: Some(0.0),
        plan: None,
        step_results: Vec::new(),
        failed_approaches: Vec::new(),
        reflection_count: 0.0,
        last_reflection: None,
        consecutive_errors: 0.0,
        learned_insights: Vec::new(),
        reflection_override_count: 0.0,
        loop_detection_blocked: false,
    }
}

pub fn can_transition(from: AgentPhase, to: AgentPhase) -> bool {
    use AgentPhase as P;
    match from {
        P::Planning => matches!(to, P::Executing | P::Replanning | P::Failed),
        P::Executing => matches!(to, P::Reflecting | P::Complete | P::Failed),
        P::Reflecting => matches!(to, P::Executing | P::Replanning | P::Complete | P::Failed),
        // REPLANNING -> REPLANNING is the only self-edge: a gate can ask to replan again
        // before the loop has left REPLANNING.
        P::Replanning => matches!(to, P::Executing | P::Replanning | P::Failed),
        P::Complete | P::Failed => false,
    }
}

pub fn transition_phase(state: &AgentState, to: AgentPhase) -> Result<AgentState, ContractError> {
    if !can_transition(state.phase, to) {
        return Err(ContractError::InvalidPhaseTransition {
            from: state.phase.as_str(),
            to: to.as_str(),
        });
    }
    Ok(AgentState {
        phase: to,
        ..state.clone()
    })
}
