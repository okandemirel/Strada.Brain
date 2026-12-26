//! Who gives the second opinion on a worker's output.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::ExecutionRole;
use sb_js::{to_lower_case, trim};
use sb_providers::agents::providers::provider_identity::{
    canonicalize_provider_name, provider_record_key,
};

use super::assign::{
    build_catalog_assignment_metadata, build_static_supervisor_assignment,
    resolve_provider_model_id,
};
use super::types::{SupervisorAssignment, SupervisorRoutingContext};
use crate::agents::providers::selection::reviewer_choice::{Apart, substituted_reviewer};

pub fn resolve_consensus_review_assignment(
    ctx: &SupervisorRoutingContext,
    preferred_reviewer: &SupervisorAssignment,
    current_assignment: &SupervisorAssignment,
    identity_key: &str,
) -> Result<Option<SupervisorAssignment>, AppError> {
    let routed =
        routed_consensus_reviewer(ctx, preferred_reviewer, current_assignment, identity_key)?;
    let Some(routed) = routed else {
        return Ok(None);
    };
    substituted_reviewer(ctx, routed, current_assignment, identity_key, Apart::OtherSeat)
        .map(Some)
}

fn routed_consensus_reviewer(
    ctx: &SupervisorRoutingContext,
    preferred: &SupervisorAssignment,
    current: &SupervisorAssignment,
    identity_key: &str,
) -> Result<Option<SupervisorAssignment>, AppError> {
    // Compared by seat: the chain's spelling and the routable list's differ.
    let current_seat = provider_record_key(&current.provider_name);
    // The reviewer runs bare: a chain's tail holds the executor's own seat.
    if provider_record_key(&preferred.provider_name) != current_seat
        && ctx.health.is_available(&preferred.provider_name)
        && let Some(provider) = ctx.provider_manager.get_primary_provider_by_name(
            &preferred.provider_name,
            preferred.model_id.as_deref(),
        )?
    {
        return Ok(Some(SupervisorAssignment {
            provider,
            ..preferred.clone()
        }));
    }

    // What may route, not every credential.
    let candidates = match ctx.provider_manager.list_routable()? {
        Some(candidates) => candidates,
        None => ctx.provider_manager.list_available()?,
    };
    for candidate in candidates {
        if provider_record_key(&candidate.name) == current_seat
            || !ctx.health.is_available(&candidate.name)
        {
            continue;
        }
        let name = canonicalize_provider_name(Some(&candidate.name))
            .unwrap_or_else(|| to_lower_case(trim(&candidate.name)));
        let model = resolve_provider_model_id(ctx, &candidate.name, identity_key)?;
        // A seat that cannot be built is no reviewer, and the next one is tried.
        let Some(provider) = ctx
            .provider_manager
            .get_primary_provider_by_name(&name, model.as_deref())?
        else {
            continue;
        };
        let metadata = build_catalog_assignment_metadata(
            ctx,
            &name,
            model.as_deref(),
            identity_key,
            None,
        )?;
        return Ok(Some(build_static_supervisor_assignment(
            ExecutionRole::Reviewer,
            &name,
            model.as_deref(),
            Rc::clone(&provider),
            "selected an alternate reviewer to keep consensus verification cross-provider",
            None,
            Some(metadata),
        )));
    }
    Ok(None)
}
