//! `agents/providers/selection/run-choice.ts`: the choice for a run of its own (a supervisor
//! node, a delegated sub-agent), made once before it starts.

use sb_contracts::AppError;

use super::model_selector::{
    PickedProviders, Substitution, SubstitutionRequest, assign_run, selector_installed,
    substitute_model,
};
use super::model_verdicts::note_run_kind;

/// `request` without `ownRun` and `held`, which this sets.
pub fn choose_for_run(
    providers: &dyn PickedProviders,
    run: &str,
    request: &SubstitutionRequest,
) -> Result<Option<Substitution>, AppError> {
    if !selector_installed() {
        return Ok(None);
    }
    note_run_kind(run, request.kind);
    let request = SubstitutionRequest {
        own_run: Some(true),
        held: Some(false),
        ..request.clone()
    };
    let Some(substitution) = substitute_model(providers, &request) else {
        return Ok(None);
    };
    // A pick this manager cannot run (a seat outside its chain) is no pick.
    if !providers.can_build_picked()
        || providers
            .build_picked_provider(&substitution.pick, &substitution.baseline, Some(&[]))?
            .is_none()
    {
        return Ok(None);
    }
    assign_run(run, substitution.clone());
    Ok(Some(substitution))
}
