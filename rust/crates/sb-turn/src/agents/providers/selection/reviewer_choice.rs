//! `agents/providers/selection/reviewer-choice.ts`: today's reviewer is the baseline, a
//! replacement needs a strong record over all work, and it is never the model whose work is
//! reviewed.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::ExecutionRole;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_identity::provider_record_key;
use sb_providers::agents::providers::selection::conversation_hold::seat_model_key;
use sb_providers::agents::providers::selection::model_chooser::{ChoiceRole, SeatModel};
use sb_providers::agents::providers::selection::model_selector::{
    SubstitutionRequest, picked_provider,
};

use crate::agents::orchestrator_supervisor_routing::{
    SupervisorAssignment, SupervisorRoutingContext, build_catalog_assignment_metadata,
    build_static_supervisor_assignment,
};

/// `other-seat` for a cross-provider review; `other-model` may stay on the worker's seat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Apart {
    OtherSeat,
    OtherModel,
}

pub fn substituted_reviewer(
    ctx: &SupervisorRoutingContext,
    reviewer: SupervisorAssignment,
    worker: &SupervisorAssignment,
    identity_key: &str,
    apart: Apart,
) -> Result<SupervisorAssignment, AppError> {
    let worker_seat = provider_record_key(&worker.provider_name);
    let worker_model = worker
        .model_id
        .as_deref()
        .map(|model| seat_model_key(&worker_seat, model));
    let mut request = SubstitutionRequest::new(
        WorkloadType::Review,
        provider_record_key(&reviewer.provider_name),
    );
    request.role = Some(ChoiceRole::Unmeasured);
    request.model = reviewer.model_id.clone();
    request.identity_key = Some(identity_key.to_owned());
    request.held = Some(false);
    request.allows = Some(Rc::new(move |candidate: &SeatModel| match apart {
        Apart::OtherSeat => candidate.seat != worker_seat,
        Apart::OtherModel => {
            Some(seat_model_key(&candidate.seat, &candidate.model)) != worker_model
        }
    }));
    let Some((substitution, provider)) =
        picked_provider(ctx.provider_manager.as_ref(), &request, Some(&[]))?
    else {
        return Ok(reviewer);
    };
    let pick = substitution.pick;
    let metadata = build_catalog_assignment_metadata(
        ctx,
        &pick.seat,
        Some(&pick.model),
        identity_key,
        None,
    )?;
    Ok(build_static_supervisor_assignment(
        ExecutionRole::Reviewer,
        &pick.seat,
        Some(&pick.model),
        provider,
        &reviewer.reason,
        reviewer.trace_source,
        Some(metadata),
    ))
}
