//! `agents/providers/selection/clarification-review-assignment.ts`: who reviews whether a
//! clarification stays internal or is put to the user.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{ExecutionRole, ExecutionTraceSource};

use super::reviewer_choice::{Apart, substituted_reviewer};
use crate::agents::orchestrator_supervisor_routing::{
    CatalogAssignmentMetadata, SupervisorAssignment, SupervisorExecutionStrategy,
    SupervisorRoutingContext, active_seat_name, build_catalog_assignment_metadata,
    build_static_supervisor_assignment, resolve_provider_model_id,
};

const REASON: &str =
    "reviewed whether clarification should stay internal or be surfaced to the user";

pub fn clarification_review_assignment(
    ctx: &SupervisorRoutingContext,
    identity_key: &str,
    strategy: Option<&SupervisorExecutionStrategy>,
) -> Result<SupervisorAssignment, AppError> {
    if let Some(strategy) = strategy {
        let reviewer = &strategy.reviewer;
        let routed = build_static_supervisor_assignment(
            ExecutionRole::Reviewer,
            &reviewer.provider_name,
            reviewer.model_id.as_deref(),
            Rc::clone(&reviewer.provider),
            REASON,
            Some(ExecutionTraceSource::ClarificationReview),
            Some(CatalogAssignmentMetadata {
                assignment_version: reviewer.assignment_version,
                catalog_version: reviewer.catalog_version.clone(),
            }),
        );
        return substituted_reviewer(
            ctx,
            routed,
            &strategy.executor,
            identity_key,
            Apart::OtherModel,
        );
    }

    let provider = ctx.provider_manager.get_provider(identity_key)?;
    let seat = active_seat_name(ctx, identity_key, &provider)?;
    let model = resolve_provider_model_id(ctx, &seat, identity_key)?;
    // With no strategy the chat's own model reviews itself, so it is the worker here too.
    let metadata =
        build_catalog_assignment_metadata(ctx, &seat, model.as_deref(), identity_key, None)?;
    let own = build_static_supervisor_assignment(
        ExecutionRole::Reviewer,
        &seat,
        model.as_deref(),
        provider,
        REASON,
        Some(ExecutionTraceSource::ClarificationReview),
        Some(metadata),
    );
    substituted_reviewer(ctx, own.clone(), &own, identity_key, Apart::OtherModel)
}
