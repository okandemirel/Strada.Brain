//! `agent-core/runner/assemble-step-context.ts`: the step's context before its one model call.

use sb_contracts::AppError;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::providers::provider_core_interface::ToolDefinition;
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};

use super::agent_runner::RunnerMode;
use super::orchestrator_port::{
    OrchestratorPort, PrepareIterationParams, PreparedIteration, RunSetup, TrimMode,
};

/// Everything non-interactive trims as "background".
fn trim_mode(mode: RunnerMode) -> TrimMode {
    if mode == RunnerMode::Interactive {
        TrimMode::Interactive
    } else {
        TrimMode::Background
    }
}

/// `JSON.stringify(definition).length`.
fn schema_chars(definition: &ToolDefinition) -> Result<f64, AppError> {
    let mut object = Object::new();
    object.insert("name", Value::String(definition.name.as_str().into()));
    object.insert(
        "description",
        Value::String(definition.description.as_str().into()),
    );
    object.insert(
        "input_schema",
        Value::Object(definition.input_schema.clone()),
    );
    let text = stringify(&Value::Object(object)).map_err(|e| AppError::new(e.to_string()))?;
    Ok(text.encode_utf16().count() as f64)
}

pub struct Step<'a> {
    pub prompt: &'a JsString,
    pub state: &'a AgentState,
    pub mode: RunnerMode,
}

pub fn assemble_step_context(
    port: &dyn OrchestratorPort,
    setup: &RunSetup,
    step: &Step<'_>,
) -> Result<PreparedIteration, AppError> {
    let prepared = port.prepare_iteration(PrepareIterationParams {
        prompt: step.prompt.clone(),
        identity_key: setup.identity_key.clone(),
        agent_state: step.state.clone(),
        execution_journal: setup.execution_journal.clone(),
        system_prompt: setup.system_prompt.clone(),
        fallback_provider: setup.fallback_provider.clone(),
        tool_turn_affinity: None,
        enable_goal_detection: setup.enable_goal_detection,
        iteration_health: setup.iteration_health.clone(),
    })?;
    port.trim_context_window(&setup.session, trim_mode(step.mode))?;
    // Everything the call sends besides the history: the turn context rides at its end.
    let mut sent = prepared.active_prompt.units().to_vec();
    sent.extend_from_slice(prepared.turn_context.units());
    let mut tool_chars = 0.0;
    for definition in &prepared.current_tool_definitions {
        tool_chars += schema_chars(definition)?;
    }
    // The arguments are read in the original's order: the tool sizes come last.
    port.maybe_compact_session(
        &setup.session,
        &prepared.current_assignment.provider_name,
        prepared.current_assignment.model_id.as_deref(),
        &JsString::from_units(sent),
        tool_chars,
    )?;
    Ok(prepared)
}
