//! Whether a draft needs a synthesis pass before the person reads it.

use sb_contracts::agent_core::routing::routing_types::{
    TaskClassification, TaskComplexity, TaskType,
};
use sb_contracts::agents::agent_state::AgentState;
use sb_js::{JsError, JsString};

use crate::re::fixed;

// Raw tool output that needs rewriting: `{` must open a line and be followed by a quoted key.
fixed!(
    RAW_TOOL_OUTPUT_RE,
    r#"```(?:json|xml|diff|patch)|<tool_result>|^\s*\{"[a-zA-Z]"#,
    "m"
);

pub(crate) fn holds_raw_tool_output(draft: &JsString) -> Result<bool, JsError> {
    RAW_TOOL_OUTPUT_RE.clone().try_test(draft.units())
}

/// `false` when the response is already what the person should read.
pub fn should_synthesize(
    draft: &JsString,
    agent_state: &AgentState,
    classification: Option<TaskClassification>,
) -> Result<bool, JsError> {
    // What the bypass needs is that the run used no tools at all; either counter states it.
    if agent_state.iteration > 0.0 || !agent_state.step_results.is_empty() {
        return Ok(true);
    }
    if holds_raw_tool_output(draft)? {
        return Ok(true);
    }
    if classification.is_some_and(|c| {
        matches!(
            c.r#type,
            TaskType::Conversational | TaskType::SimpleQuestion
        )
    }) {
        return Ok(false);
    }
    let is_low_complexity = classification.is_some_and(|c| {
        matches!(
            c.complexity,
            TaskComplexity::Trivial | TaskComplexity::Simple
        )
    });
    Ok(!(is_low_complexity && draft.len() < 2000))
}
