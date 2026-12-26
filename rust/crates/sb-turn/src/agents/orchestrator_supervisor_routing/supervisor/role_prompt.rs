//! The section of the system prompt that tells a worker its role.

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::ExecutionRole;
use sb_providers::agents::providers::provider_knowledge::{
    CapabilityView, build_provider_intelligence,
};

use super::types::{SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRoutingContext};

pub fn build_supervisor_role_prompt(
    ctx: &SupervisorRoutingContext,
    strategy: &SupervisorExecutionStrategy,
    assignment: &SupervisorAssignment,
) -> Result<String, AppError> {
    let capabilities = ctx.provider_manager.get_provider_capabilities(
        &assignment.provider_name,
        assignment.model_id.as_deref(),
    )?;
    let worker = |label: &str, a: &SupervisorAssignment| {
        format!("- {label}: {} ({})", a.provider_name, a.reason)
    };
    let mut lines: Vec<String> = [
        "## Orchestrator Assignment",
        "Strada Brain has already analyzed the user request and owns the overall decision-making.",
        "You are serving as a worker inside that orchestrated execution plan.",
    ]
    .map(str::to_owned)
    .to_vec();
    lines.extend([
        format!("Current worker role: {}", assignment.role),
        String::new(),
        "Execution strategy:".to_owned(),
        worker("Planner", &strategy.planner),
        worker("Executor", &strategy.executor),
        worker("Reviewer", &strategy.reviewer),
        worker("Synthesizer", &strategy.synthesizer),
        String::new(),
        "Role contract:".to_owned(),
        "- Do not emit internal tool-run checklists or instructions telling Strada which tools to invoke next. Use tools directly or return only phase-appropriate analysis.".to_owned(),
    ]);
    let contract: &[&str] = match assignment.role {
        ExecutionRole::Planner => &[
            "- Produce or revise the plan only.",
            "- Do not take over the full user conversation.",
            "- Give the executor concrete, verifiable steps.",
        ],
        ExecutionRole::Executor => &[
            "- Execute the current plan and use tools when needed.",
            "- Do not treat your draft as the final user-facing answer.",
            "- Leave final presentation to the synthesizer unless the orchestrator explicitly surfaces a blocker.",
            "- If the task is still locally inspectable, do not hand it back to the user as a clarification request.",
        ],
        ExecutionRole::Reviewer => &[
            "- Evaluate progress, verification, and failure signals.",
            "- Decide whether execution should continue, replan, or complete.",
            "- Do not rewrite the whole conversation as the final user answer.",
            "- Decide whether ambiguity is internally resolvable or truly requires user clarification.",
        ],
        ExecutionRole::Synthesizer => &[
            "- Produce the final user-facing response for the orchestrator.",
            "- Preserve verified facts and blockers only.",
            "- Never mention internal control markers or provider identities.",
            "- Only ask the user a clarifying question when clarification review explicitly approved it.",
        ],
    };
    lines.extend(contract.iter().map(|&line| line.to_owned()));
    let intelligence = build_provider_intelligence(
        &assignment.provider_name,
        assignment.model_id.as_deref(),
        ctx.model_intelligence.as_deref(),
        capabilities.as_ref().map(CapabilityView::Full),
        Some(&assignment.provider_name),
    );
    Ok(format!("\n\n{}\n{intelligence}\n", lines.join("\n")))
}
