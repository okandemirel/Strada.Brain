//! `src/core/bootstrap-stages/stage-supervisor-scores.test.ts`.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_app::core::bootstrap_stages::stage_supervisor::{
    SupervisorProviders, build_provider_descriptors,
};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::providers::provider_types::ProviderExecutionCandidate;
use sb_goals::supervisor::supervisor_types::CapabilityTag;
use sb_orchestrate::supervisor::supervisor_verification::VerifierProviders;
use sb_providers::agents::providers::selection::model_selector::PickedProviders;

struct Providers;

impl PickedProviders for Providers {}

impl VerifierProviders for Providers {
    fn list_execution_candidates(
        &self,
        _: Option<&str>,
    ) -> Option<Result<Vec<(String, Option<String>)>, AppError>> {
        None
    }
    fn get_provider_by_name(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(None)
    }
    fn get_primary_provider_by_name(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Option<Result<Option<Rc<dyn IAIProvider>>, AppError>> {
        None
    }
    fn allows_provider(&self, _: &str) -> Option<bool> {
        None
    }
}

impl SupervisorProviders for Providers {
    fn routable(&self) -> Vec<ProviderExecutionCandidate> {
        [("claude", "sonnet"), ("openai", "gpt")]
            .iter()
            .map(|(name, model)| ProviderExecutionCandidate {
                name: (*name).to_owned(),
                default_model: (*model).to_owned(),
                ..ProviderExecutionCandidate::default()
            })
            .collect()
    }
    fn capabilities(&self, _: &str, _: Option<&str>) -> Option<ProviderCapabilities> {
        Some(ProviderCapabilities {
            tool_calling: true,
            vision: false,
            thinking_supported: Some(false),
            context_window: Some(200_000.0),
            ..ProviderCapabilities::default()
        })
    }
    fn by_name(&self, _: &str) -> Option<Rc<dyn IAIProvider>> {
        None
    }
    fn allows(&self, _: &str) -> bool {
        true
    }
    fn on_chain(&self) -> Result<Rc<dyn IAIProvider>, AppError> {
        Err(AppError::new("not asked"))
    }
}

#[test]
fn supervisor_provider_descriptors_lifts_capability_scores_from_behavioral_profiles_claude_plans_openai_implements()
 {
    let descriptors = build_provider_descriptors(&Providers);
    let score = |name: &str, tag: CapabilityTag| {
        let found = descriptors.iter().find(|d| d.name == name).unwrap();
        found.scores.iter().find(|(t, _)| *t == tag).unwrap().1
    };
    assert!(score("claude", CapabilityTag::Reasoning) > score("openai", CapabilityTag::Reasoning));
    assert!(score("openai", CapabilityTag::Speed) > score("claude", CapabilityTag::Speed));
}
