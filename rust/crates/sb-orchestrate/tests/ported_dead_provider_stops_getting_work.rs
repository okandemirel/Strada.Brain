//! `supervisor/dead-provider-stops-getting-work.test.ts`: the real health registry, the real
//! failure routing and the real assigner, wired as bootstrap wires them.

#![allow(clippy::unwrap_used, clippy::string_slice)]

use sb_contracts::goals::types::{GoalNode, GoalStatus};
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, CapabilityTag, Preference, TaggedGoalNode,
};
use sb_orchestrate::supervisor::provider_assigner::{
    DEFAULT_DIVERSITY_CAP, ProviderAssigner, ProviderDescriptor, registry_liveness,
};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_turn::agents::orchestrator_runtime_utils::providers::health_recording::{
    HealthFailureOptions, record_provider_health_failure,
};

const CYCLE_403: &str = concat!(
    r#"Kimi (Moonshot) API error 403: {"error":{"message":"You've reached your usage limit "#,
    r#"for this billing cycle. Your quota will be refreshed in the next cycle."}}"#,
);

fn tagged(
    id: &str,
    task: &str,
    primary: &[CapabilityTag],
    preference: Preference,
) -> TaggedGoalNode {
    TaggedGoalNode {
        node: GoalNode {
            id: id.to_owned(),
            parent_id: None,
            task: task.into(),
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
}

fn descriptor(name: &str) -> ProviderDescriptor {
    ProviderDescriptor {
        name: name.to_owned(),
        model: String::new(),
        scores: vec![(CapabilityTag::CodeGen, 0.9), (CapabilityTag::ToolUse, 0.9)],
    }
}

fn work(id: &str, task: &str) -> TaggedGoalNode {
    tagged(id, task, &[CapabilityTag::CodeGen], Preference::Quality)
}

fn assigned_names(assigner: &ProviderAssigner, nodes: &[TaggedGoalNode]) -> Vec<String> {
    assigner
        .assign_nodes(nodes, DEFAULT_DIVERSITY_CAP, None)
        .unwrap()
        .into_iter()
        .map(|n| n.assigned_provider.unwrap_or_else(|| "(none)".to_owned()))
        .collect()
}

fn registry() -> ProviderHealthRegistry {
    ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default())
}

fn assigner(registry: &ProviderHealthRegistry) -> ProviderAssigner {
    ProviderAssigner::new(
        vec![
            descriptor("OpenCode (Zen/Go)"),
            descriptor("Kimi (Moonshot)"),
        ],
        registry_liveness(Some(registry.clone())),
        None,
    )
}

fn refuse(registry: &ProviderHealthRegistry) {
    record_provider_health_failure(
        registry,
        "Kimi (Moonshot)",
        &CYCLE_403.into(),
        HealthFailureOptions {
            is_single_provider: Some(true),
            retry_after_ms: None,
            error: None,
        },
    )
    .unwrap();
}

fn count(assigner: &ProviderAssigner, name: &str) -> usize {
    let nodes: Vec<TaggedGoalNode> = ["n1", "n2", "n3", "n4"]
        .iter()
        .map(|id| work(id, "write a service"))
        .collect();
    assigned_names(assigner, &nodes)
        .iter()
        .filter(|n| *n == name)
        .count()
}

fn world(body: impl FnOnce() + 'static) {
    let dir = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("error", &dir.join("test.log")).unwrap();
    sb_rt::run(async move { body() }).unwrap();
}

#[test]
fn hands_nothing_to_a_provider_that_just_exhausted_its_billing_cycle() {
    world(|| {
        let registry = registry();
        let assigner = assigner(&registry);
        assert!(
            count(&assigner, "kimi") > 0,
            "kimi should be usable before it refuses"
        );
        refuse(&registry);
        assert_eq!(
            count(&assigner, "kimi"),
            0,
            "a dead provider is still being given goals"
        );
    });
}

#[test]
fn keeps_the_work_moving_instead_of_stalling() {
    world(|| {
        let registry = registry();
        let assigner = assigner(&registry);
        refuse(&registry);
        assert_eq!(
            count(&assigner, "opencode"),
            4,
            "the live provider must absorb the work"
        );
        assert_eq!(count(&assigner, "(none)"), 0);
    });
}

#[test]
fn is_still_benched_well_beyond_the_short_cooldown() {
    world(|| {
        let registry = registry();
        refuse(&registry);
        let benched = registry.unavailable_providers().unwrap();
        let until = benched.iter().find(|p| p.starts_with("kimi"));
        let stamp = until
            .and_then(|u| u.split_once("until "))
            .and_then(|(_, rest)| rest.split_once(')'))
            .map(|(stamp, _)| stamp);
        let stamp = stamp.expect("no expiry reported for a benched provider");
        assert!(
            sb_js::date::parse(stamp) - sb_rt::date_now() > 60.0 * 60.0 * 1000.0,
            "a billing-cycle quota was benched for minutes, not hours"
        );
    });
}
