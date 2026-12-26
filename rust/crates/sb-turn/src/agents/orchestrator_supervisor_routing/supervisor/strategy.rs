//! The strategy of a whole request: four roles, the model substitution, and the pinned tool
//! turn.

use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionRole, ExecutionTraceSource, TaskClassification, TaskType,
};
use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::{to_lower_case, trim};
use sb_providers::agents::providers::provider_identity::canonicalize_provider_name;
use sb_providers::agents::providers::selection::conversation_hold::seat_model_key;
use sb_providers::agents::providers::selection::model_selector::{
    Substitution, SubstitutionRequest, picked_provider,
};
use sb_providers::agents::providers::selection::model_verdicts::task_type_to_workload;

use super::assign::{
    CatalogAssignmentMetadata, SupervisorAssignmentRequest, build_catalog_assignment_metadata,
    build_static_supervisor_assignment, canonical_or_same, get_provider_by_name_or_fallback,
    record_unscored_selection, resolve_supervisor_assignment,
};
use super::types::{SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRoutingContext};

fn served_key(assignment: &SupervisorAssignment) -> String {
    seat_model_key(
        &assignment.provider_name,
        assignment.model_id.as_deref().unwrap_or_default(),
    )
}

/// The chooser's substitution for the worker conversation: planner, executor and synthesizer,
/// judged against the executor.
fn with_model_selection(
    ctx: &SupervisorRoutingContext,
    mut strategy: SupervisorExecutionStrategy,
    identity_key: &str,
) -> Result<SupervisorExecutionStrategy, AppError> {
    let worker = strategy.executor.clone();
    let mut request = SubstitutionRequest::new(
        task_type_to_workload(strategy.task.r#type),
        worker.provider_name.clone(),
    );
    request.model = worker.model_id.clone();
    request.identity_key = Some(identity_key.to_owned());
    request.task = Some(strategy.task);
    let Some((substitution, provider)) =
        picked_provider(ctx.provider_manager.as_ref(), &request, None)?
    else {
        return Ok(strategy);
    };
    let Substitution { pick, baseline, .. } = substitution;
    let picked = |assignment: &SupervisorAssignment| -> Result<SupervisorAssignment, AppError> {
        let metadata = build_catalog_assignment_metadata(
            ctx,
            &pick.seat,
            Some(&pick.model),
            identity_key,
            None,
        )?;
        let mut out = build_static_supervisor_assignment(
            assignment.role,
            &pick.seat,
            Some(&pick.model),
            Rc::clone(&provider),
            &format!("model selection: {}", pick.why),
            None,
            Some(metadata),
        );
        out.substitution = Some(Substitution {
            pick: pick.clone(),
            baseline: baseline.clone(),
            assigned: false,
        });
        Ok(out)
    };
    let planner = picked(&strategy.planner)?;
    let executor = picked(&strategy.executor)?;
    let synthesizer = picked(&strategy.synthesizer)?;
    // The pick must not review its own work: review then stays with what it replaced.
    if served_key(&strategy.reviewer) == seat_model_key(&pick.seat, &pick.model) {
        strategy.reviewer = SupervisorAssignment {
            role: ExecutionRole::Reviewer,
            reason: "kept review on the model the worker's substitute replaced".to_owned(),
            ..worker
        };
    }
    strategy.planner = planner;
    strategy.executor = executor;
    strategy.synthesizer = synthesizer;
    let served: HashSet<String> = [
        &strategy.planner,
        &strategy.executor,
        &strategy.reviewer,
        &strategy.synthesizer,
    ]
    .into_iter()
    .map(served_key)
    .collect();
    strategy.uses_multiple_providers = served.len() > 1;
    Ok(strategy)
}

/// A later role that reuses an earlier one's worker.
fn reused(
    role: ExecutionRole,
    from: &SupervisorAssignment,
    reason: &str,
) -> SupervisorAssignment {
    build_static_supervisor_assignment(
        role,
        &from.provider_name,
        from.model_id.as_deref(),
        Rc::clone(&from.provider),
        reason,
        None,
        Some(CatalogAssignmentMetadata {
            assignment_version: from.assignment_version,
            catalog_version: from.catalog_version.clone(),
        }),
    )
}

pub fn build_supervisor_execution_strategy(
    ctx: &SupervisorRoutingContext,
    prompt: &str,
    identity_key: &str,
    fallback_provider: &Rc<dyn IAIProvider>,
    project_world_fingerprint: Option<&str>,
) -> Result<SupervisorExecutionStrategy, AppError> {
    let task = ctx.task_classifier.classify(prompt);
    let active = ctx.provider_manager.get_active_info(identity_key)?;
    if let Some(active) = &active
        && active.selection_mode.as_deref() == Some("strada-hard-pin")
    {
        let pinned_name =
            canonical_or_same(active.provider_name.as_deref().unwrap_or_default());
        let metadata = build_catalog_assignment_metadata(
            ctx,
            &pinned_name,
            active.model.as_deref(),
            identity_key,
            None,
        )?;
        // Every role runs on the pin; one entry per turn says so.
        record_unscored_selection(
            ctx,
            task,
            identity_key,
            &pinned_name,
            "honored the explicit user hard pin",
        )?;
        let pinned = |role: ExecutionRole, reason: &str| {
            build_static_supervisor_assignment(
                role,
                &pinned_name,
                active.model.as_deref(),
                Rc::clone(fallback_provider),
                reason,
                Some(ExecutionTraceSource::SupervisorStrategy),
                Some(metadata.clone()),
            )
        };
        return Ok(SupervisorExecutionStrategy {
            task,
            planner: pinned(
                ExecutionRole::Planner,
                "honored the explicit user hard pin for planning",
            ),
            executor: pinned(
                ExecutionRole::Executor,
                "honored the explicit user hard pin for execution",
            ),
            reviewer: pinned(
                ExecutionRole::Reviewer,
                "honored the explicit user hard pin for review",
            ),
            synthesizer: pinned(
                ExecutionRole::Synthesizer,
                "honored the explicit user hard pin for synthesis",
            ),
            uses_multiple_providers: false,
            provider_pinned: true,
        });
    }
    let active_name = active.as_ref().and_then(|a| a.provider_name.as_deref());
    let fallback_name = canonicalize_provider_name(active_name)
        .or_else(|| canonicalize_provider_name(Some(&fallback_provider.name())))
        .unwrap_or_else(|| to_lower_case(trim(&fallback_provider.name())));
    let selected = get_provider_by_name_or_fallback(
        ctx,
        active_name,
        &fallback_name,
        fallback_provider,
        active.as_ref().and_then(|a| a.model.as_deref()),
    )?;

    let resolve = |role: ExecutionRole,
                   task: TaskClassification,
                   phase: Option<&str>,
                   name: &str,
                   provider: &Rc<dyn IAIProvider>| {
        resolve_supervisor_assignment(
            ctx,
            &SupervisorAssignmentRequest {
                role,
                task,
                phase,
                identity_key,
                fallback_name: name,
                fallback_provider: provider,
                task_description: Some(prompt),
                project_world_fingerprint,
            },
        )
    };
    let of_type = |r#type: TaskType| TaskClassification { r#type, ..task };

    let planner = resolve(
        ExecutionRole::Planner,
        of_type(TaskType::Planning),
        Some("planning"),
        &selected.provider_name,
        &selected.provider,
    )?;
    let executor = resolve(
        ExecutionRole::Executor,
        task,
        Some("executing"),
        &selected.provider_name,
        &selected.provider,
    )?;
    let mut reviewer = resolve(
        ExecutionRole::Reviewer,
        of_type(TaskType::CodeReview),
        Some("reflecting"),
        &planner.provider_name,
        &planner.provider,
    )?;
    if reviewer.provider_name == executor.provider_name
        && planner.provider_name != executor.provider_name
    {
        reviewer = reused(
            ExecutionRole::Reviewer,
            &planner,
            "reused the planning worker as reviewer to keep execution and review separated",
        );
    }

    let mut synthesizer = resolve(
        ExecutionRole::Synthesizer,
        of_type(TaskType::SimpleQuestion),
        None,
        &reviewer.provider_name,
        &reviewer.provider,
    )?;
    if synthesizer.provider_name == executor.provider_name {
        if reviewer.provider_name != executor.provider_name {
            synthesizer = reused(
                ExecutionRole::Synthesizer,
                &reviewer,
                "reused the reviewer as the user-facing synthesis worker to keep execution separate",
            );
        } else if planner.provider_name != executor.provider_name {
            synthesizer = reused(
                ExecutionRole::Synthesizer,
                &planner,
                "reused the planner as the user-facing synthesis worker to keep execution separate",
            );
        }
    }

    let unique: HashSet<&str> = [&planner, &executor, &reviewer, &synthesizer]
        .into_iter()
        .map(|a| a.provider_name.as_str())
        .collect();
    let uses_multiple_providers = unique.len() > 1;

    with_model_selection(
        ctx,
        SupervisorExecutionStrategy {
            task,
            planner,
            executor,
            reviewer,
            synthesizer,
            uses_multiple_providers,
            provider_pinned: false,
        },
        identity_key,
    )
}

fn assignment_for_phase(
    strategy: &SupervisorExecutionStrategy,
    phase: AgentPhase,
) -> &SupervisorAssignment {
    match phase {
        AgentPhase::Planning | AgentPhase::Replanning => &strategy.planner,
        AgentPhase::Reflecting => &strategy.reviewer,
        AgentPhase::Executing | AgentPhase::Complete | AgentPhase::Failed => &strategy.executor,
    }
}

pub fn get_pinned_tool_turn_assignment(
    strategy: &SupervisorExecutionStrategy,
    phase: AgentPhase,
    pinned_provider: Option<&SupervisorAssignment>,
) -> SupervisorAssignment {
    let current = assignment_for_phase(strategy, phase);
    let Some(pinned) = pinned_provider
        .filter(|_| !matches!(phase, AgentPhase::Complete | AgentPhase::Failed))
    else {
        return current.clone();
    };
    let mut out = build_static_supervisor_assignment(
        current.role,
        &pinned.provider_name,
        pinned.model_id.as_deref(),
        Rc::clone(&pinned.provider),
        "kept the active tool-turn provider pinned to preserve provider-specific tool context",
        Some(ExecutionTraceSource::ToolTurnAffinity),
        Some(CatalogAssignmentMetadata {
            assignment_version: pinned.assignment_version,
            catalog_version: pinned.catalog_version.clone(),
        }),
    );
    out.substitution = pinned.substitution.clone();
    out
}
