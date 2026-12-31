//! The one case of `src/supervisor/__tests__/provider-assigner-free-seats.test.ts` that needs
//! the supervisor stage; the rest are in sb-orchestrate.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::rc::Rc;

use sb_app::core::bootstrap_stages::stage_supervisor::{
    SupervisorProviders, build_provider_descriptors,
};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::providers::provider_types::ProviderExecutionCandidate;
use sb_contracts::goals::types::{GoalNode, GoalStatus};
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, CapabilityTag, Preference, TaggedGoalNode,
};
use sb_orchestrate::supervisor::provider_assigner::{DEFAULT_DIVERSITY_CAP, ProviderAssigner};
use sb_orchestrate::supervisor::supervisor_verification::VerifierProviders;
use sb_providers::agents::providers::selection::model_selector::PickedProviders;

use CapabilityTag::{CodeGen, Creative, LongContext, Reasoning, ToolUse};

struct Routable;

impl PickedProviders for Routable {}

impl VerifierProviders for Routable {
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

impl SupervisorProviders for Routable {
    fn routable(&self) -> Vec<ProviderExecutionCandidate> {
        [
            ("opencode2", "gamma-pro"),
            ("opencode", "alpha-coder-free"),
            ("opencode3", "beta-chat-free"),
        ]
        .into_iter()
        .map(|(name, model)| ProviderExecutionCandidate {
            name: name.to_owned(),
            default_model: model.to_owned(),
            ..ProviderExecutionCandidate::default()
        })
        .collect()
    }
    fn capabilities(&self, _: &str, _: Option<&str>) -> Option<ProviderCapabilities> {
        Some(ProviderCapabilities {
            tool_calling: true,
            vision: false,
            thinking_supported: Some(false),
            context_window: Some(128_000.0),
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

fn plan(count: usize) -> Vec<TaggedGoalNode> {
    let profiles: [(&[CapabilityTag], Preference); 5] = [
        (&[Reasoning], Preference::Quality),
        (&[CodeGen], Preference::Speed),
        (&[ToolUse, CodeGen], Preference::Quality),
        (&[LongContext], Preference::Cost),
        (&[Creative], Preference::Quality),
    ];
    (0..count)
        .map(|i| {
            let (primary, preference) = profiles[i % profiles.len()];
            TaggedGoalNode {
                node: GoalNode {
                    id: format!("n{i}"),
                    parent_id: None,
                    task: format!("Task {i}").as_str().into(),
                    depends_on: Vec::new(),
                    depth: 0.0,
                    status: GoalStatus::Pending,
                    result: None,
                    error: None,
                    created_at: 0.0,
                    updated_at: 0.0,
                    started_at: None,
                    completed_at: None,
                    retry_count: None,
                    redecomposition_count: None,
                    review_status: None,
                    review_iterations: None,
                },
                capability_profile: CapabilityProfile {
                    primary: primary.to_vec(),
                    preference,
                    confidence: 0.9,
                    source: CapabilitySource::Heuristic,
                },
                time_budget_notice: None,
                assigned_provider: None,
                assigned_model: None,
            }
        })
        .collect()
}

#[test]
fn reads_each_seat_s_own_model_from_the_descriptors_bootstrap_builds() {
    let assigner = ProviderAssigner::new(
        build_provider_descriptors(&Routable),
        Rc::new(|_| true),
        None,
    );
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for node in assigner
        .assign_nodes(&plan(10), DEFAULT_DIVERSITY_CAP, None)
        .unwrap()
    {
        let key = node
            .assigned_provider
            .unwrap_or_else(|| "unassigned".to_owned());
        *counts.entry(key).or_insert(0) += 1;
    }
    let of = |name: &str| counts.get(name).copied().unwrap_or(0);
    assert_eq!(of("opencode2"), 0);
    assert_eq!(of("opencode") + of("opencode3"), 10);
}
