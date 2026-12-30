//! `agents/providers/selection/delegation-model-choice.ts`: the model of one delegated
//! sub-agent. The baseline is what the sub-agent's own manager runs; a tier the owner set is
//! left alone; a cheap-tier delegation that reviews nothing may be a trial.

use std::cell::RefCell;

use sb_contracts::AppError;
use sb_contracts::agents::multi::delegation::delegation_types::ModelTier;
use sb_js::JsString;
use sb_js::jsre::{self, RegExp};
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_identity::provider_record_key;
use sb_providers::agents::providers::selection::model_chooser::{ChoiceRole, Tier};
use sb_providers::agents::providers::selection::model_selector::{
    PickedProviders, SubstitutionRequest, selector_installed,
};
use sb_providers::agents::providers::selection::model_verdicts::task_type_to_workload;
use sb_providers::agents::providers::selection::run_choice::choose_for_run;

use crate::agents::multi::delegation::tier_router::TierRouter;

thread_local! {
    static REVIEW: RefCell<RegExp> = RefCell::new(jsre::fixed("review", "iu"));
}

/// `DELEGATION_TIER_<TIER>` in the environment, or an override of the tier or the type.
pub fn tier_pinned(
    tier: ModelTier,
    router: Option<&TierRouter>,
    r#type: Option<&str>,
    env: &Env,
) -> bool {
    let key = format!("DELEGATION_TIER_{}", sb_js::to_upper_case(tier.as_str()));
    if env
        .get(&key)
        .is_some_and(|value| !sb_js::trim(value).is_empty())
    {
        return true;
    }
    router.is_some_and(|router| {
        router.get_override(tier.as_str()).is_some()
            || r#type.is_some_and(|r#type| router.get_override(r#type).is_some())
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunModel {
    pub name: String,
    pub model: String,
}

pub struct DelegationChoiceRequest<'a> {
    /// The sub-agent's run id.
    pub run: &'a str,
    pub tier: ModelTier,
    pub r#type: &'a str,
    /// The task, or what classifying it throws when it is not text.
    pub task: Result<&'a JsString, &'a AppError>,
    /// Set on a retry at a higher tier, which is never a trial.
    pub escalated_from: Option<ModelTier>,
    /// The sub-agent's chat: its manager is asked what it runs there.
    pub chat_id: &'a str,
    /// What the tier resolved to: all that is known with model selection off.
    pub spec: RunModel,
}

/// What the sub-agent runs, and the substitution to hand its run when that is not what its
/// manager would run by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DelegationChoice {
    pub runs: RunModel,
    pub chosen: Option<RunModel>,
}

pub fn delegation_model_choice(
    providers: &dyn PickedProviders,
    router: Option<&TierRouter>,
    request: &DelegationChoiceRequest<'_>,
    env: &Env,
) -> Result<DelegationChoice, AppError> {
    let active = if selector_installed() {
        providers.get_active_info(request.chat_id)?
    } else {
        None
    };
    let baseline = active.and_then(|active| {
        let name = active.provider_name.filter(|name| !name.is_empty())?;
        let model = active.model.filter(|model| !model.is_empty())?;
        Some(RunModel { name, model })
    });
    let Some(baseline) = baseline else {
        return Ok(DelegationChoice {
            runs: request.spec.clone(),
            chosen: None,
        });
    };
    let chosen = substituted(providers, router, request, &baseline, env)?;
    Ok(DelegationChoice {
        runs: chosen.clone().unwrap_or(baseline),
        chosen,
    })
}

fn substituted(
    providers: &dyn PickedProviders,
    router: Option<&TierRouter>,
    request: &DelegationChoiceRequest<'_>,
    baseline: &RunModel,
    env: &Env,
) -> Result<Option<RunModel>, AppError> {
    if tier_pinned(request.tier, router, Some(request.r#type), env) {
        return Ok(None);
    }
    let task =
        TaskClassifier::new().classify(&request.task.map_err(AppError::clone)?.to_string_lossy());
    let review = REVIEW.with_borrow_mut(|re| {
        re.last_index = 0;
        re.test(&request.r#type.encode_utf16().collect::<Vec<u16>>())
    });
    let kind = if review {
        WorkloadType::Review
    } else {
        task_type_to_workload(task.r#type)
    };
    let is_review = kind == WorkloadType::Review;
    let substitution = choose_for_run(
        providers,
        request.run,
        &SubstitutionRequest {
            // Reviewing is not measured, so only a strong record over all work may take it.
            role: Some(if is_review {
                ChoiceRole::Unmeasured
            } else {
                ChoiceRole::Worker
            }),
            model: Some(baseline.model.clone()),
            tier: Some(match request.tier {
                ModelTier::Local => Tier::Local,
                ModelTier::Cheap => Tier::Cheap,
                ModelTier::Standard => Tier::Standard,
                ModelTier::Premium => Tier::Premium,
            }),
            trial: Some(
                request.tier == ModelTier::Cheap && request.escalated_from.is_none() && !is_review,
            ),
            task: Some(task),
            ..SubstitutionRequest::new(kind, provider_record_key(&baseline.name))
        },
    )?;
    Ok(substitution.map(|substitution| RunModel {
        name: substitution.pick.seat,
        model: substitution.pick.model,
    }))
}
