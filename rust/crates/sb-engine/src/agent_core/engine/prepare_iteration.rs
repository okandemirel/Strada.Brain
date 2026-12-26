//! `engine/prepare-iteration.ts`: what every step is rebuilt from. The system prompt passes
//! through unchanged; what the step rebuilds goes into the turn context.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::TaskClassification;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::providers::provider_core_interface::ToolDefinition;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::JsString;
use sb_js::number::to_fixed;
use sb_kernel::agent_core::engine::phase_write_access::build_phase_write_notice;
use sb_kernel::agents::iteration_health_tracker::IterationHealthTracker;
use sb_session::agents::turn_context::compose_turn_context;
use sb_turn::agents::orchestrator_loop_utils::build_phase_prompt_section;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::role_prompt::build_supervisor_role_prompt;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::strategy::{
    build_supervisor_execution_strategy, get_pinned_tool_turn_assignment,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    SupervisorAssignment, SupervisorExecutionStrategy,
};
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;

use crate::agent_core::engine::engine_deps::RoutingContextSource;
pub use crate::agent_core::runner::orchestrator_port::PreparedIteration;
use crate::error::js_error;

/// The "Provider Health Awareness" turn-context section, present only after a failure.
pub fn build_provider_health_awareness(
    health: &IterationHealthTracker,
) -> Result<Option<String>, AppError> {
    let failures = health.get_total_failures();
    if failures <= 0.0 {
        return Ok(None);
    }
    let rate_pct = to_fixed(health.get_failure_rate() * 100.0, 0).map_err(js_error)?;
    let failures = sb_js::number::number_to_string(failures);
    Ok(Some(format!(
        "\n\n## Provider Health Awareness\nThe AI provider has experienced {failures} failure(s) during this task (current failure rate: {rate_pct}%). This count and the **PROVIDER HEALTH** line in reflection prompts are the health signal you receive; there is no separate health report message. Adapt your approach: use fewer tool calls per step, simplify complex operations, and consider providing partial results if the provider remains unstable. Your goal is to deliver the best possible result despite infrastructure challenges."
    )))
}

/// `PrepareIterationDeps`.
pub trait PrepareIterationDeps: RoutingContextSource {
    /// The run's tool list: the same on every call of a run.
    fn build_worker_tool_definitions(
        &self,
        task: &TaskClassification,
    ) -> Result<Vec<ToolDefinition>, AppError>;
}

#[derive(Clone)]
pub struct PrepareIterationParams {
    pub prompt: JsString,
    pub identity_key: String,
    pub agent_state: AgentState,
    pub system_prompt: JsString,
    pub fallback_provider: Rc<dyn IAIProvider>,
    pub tool_turn_affinity: Option<SupervisorAssignment>,
    pub project_world_fingerprint: Option<String>,
    pub enable_goal_detection: bool,
    pub fixed_execution_strategy: Option<SupervisorExecutionStrategy>,
    pub iteration_health: Option<Rc<IterationHealthTracker>>,
}

pub fn prepare_iteration(
    deps: &dyn PrepareIterationDeps,
    params: &PrepareIterationParams,
    execution_journal: &ExecutionJournal,
) -> Result<PreparedIteration, AppError> {
    let execution_strategy = match &params.fixed_execution_strategy {
        Some(fixed) => fixed.clone(),
        None => build_supervisor_execution_strategy(
            &deps.get_supervisor_routing_context(),
            &params.prompt.to_string_lossy(),
            &params.identity_key,
            &params.fallback_provider,
            params.project_world_fingerprint.as_deref(),
        )?,
    };

    let phase_section = build_phase_prompt_section(
        &params.agent_state,
        execution_journal,
        params.enable_goal_detection,
    )
    .map_err(js_error)?;

    let current_assignment = get_pinned_tool_turn_assignment(
        &execution_strategy,
        params.agent_state.phase,
        params.tool_turn_affinity.as_ref(),
    );
    let current_provider = Rc::clone(&current_assignment.provider);
    let current_tool_definitions = deps.build_worker_tool_definitions(&execution_strategy.task)?;
    let current_tool_names = current_tool_definitions
        .iter()
        .map(|d| d.name.clone())
        .collect();
    let role_section = build_supervisor_role_prompt(
        &deps.get_supervisor_routing_context(),
        &execution_strategy,
        &current_assignment,
    )?;
    let health_awareness = match &params.iteration_health {
        Some(health) => build_provider_health_awareness(health)?,
        None => None,
    };

    Ok(PreparedIteration {
        turn_context: compose_turn_context(&[
            Some(phase_section),
            build_phase_write_notice(params.agent_state.phase).map(JsString::from),
            Some(JsString::from(role_section)),
            health_awareness.map(JsString::from),
        ]),
        execution_strategy,
        active_prompt: params.system_prompt.clone(),
        current_assignment,
        current_provider,
        current_tool_definitions,
        current_tool_names,
    })
}
