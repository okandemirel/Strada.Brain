//! The errors this crate itself raises.

use crate::agent_core::runner::agent_runner::RunnerMode;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EngineError {
    #[error(
        "Unknown agent-core flag set id \"{wanted}\" (set via AGENT_CORE_FLAG_SET). Legal set ids: {legal}."
    )]
    UnknownFlagSet { wanted: String, legal: String },
    #[error(
        "selectAgentRunner({}): the host orchestrator lacks the Agent Core wiring hooks (createAgentCorePort/getAgentCoreClock). The v1 pass-through was deleted in cutover Step 5 — construct the host with the real port wiring (see v2-agent-runner.integration.test.ts buildHarness).",
        .mode.as_str()
    )]
    MissingWiringHooks { mode: RunnerMode },
}

/// A JavaScript error as the errors here carry it: its class is its name.
pub(crate) fn js_error(error: sb_js::JsError) -> sb_contracts::AppError {
    let mut out = sb_contracts::AppError::new(error.message);
    out.name = match error.kind {
        sb_js::ErrorKind::SyntaxError => "SyntaxError",
        sb_js::ErrorKind::TypeError => "TypeError",
        sb_js::ErrorKind::RangeError => "RangeError",
    }
    .to_owned();
    out
}

/// What the session manager threw, as the errors here carry it.
pub(crate) fn session_error(error: sb_session::SessionError) -> sb_contracts::AppError {
    match error {
        sb_session::SessionError::Collaborator(error) => error,
        sb_session::SessionError::Js(error) => js_error(error),
        other => sb_contracts::AppError::new(other.to_string()),
    }
}

/// What a handler threw, as the errors here carry it.
pub(crate) fn intervention_error(
    error: sb_turn::agents::orchestrator_intervention_pipeline::InterventionError,
) -> sb_contracts::AppError {
    use sb_turn::agents::orchestrator_intervention_pipeline::InterventionError as E;
    match error {
        E::App(error) => error,
        E::Js(error) => js_error(error),
        other => sb_contracts::AppError::new(other.to_string()),
    }
}
