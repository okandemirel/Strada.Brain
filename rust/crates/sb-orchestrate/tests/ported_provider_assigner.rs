//! `supervisor/__tests__/provider-assigner.test.ts`. `assignNode` has no counterpart: its cases
//! go through `assign_nodes` with one node. Model ids are invented.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_contracts::goals::types::{GoalNode, GoalStatus};
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, CapabilityTag, Preference, TaggedGoalNode,
};
use sb_orchestrate::supervisor::provider_assigner::{
    DEFAULT_DIVERSITY_CAP, ProviderAssigner, ProviderDescriptor,
};

use CapabilityTag::{CodeGen, Reasoning, Vision};

const TAGS: [CapabilityTag; 9] = [
    CapabilityTag::Reasoning,
    CapabilityTag::Vision,
    CapabilityTag::CodeGen,
    CapabilityTag::ToolUse,
    CapabilityTag::LongContext,
    CapabilityTag::Speed,
    CapabilityTag::Cost,
    CapabilityTag::Quality,
    CapabilityTag::Creative,
];

fn descriptor(name: &str, model: &str, scores: [f64; 9]) -> ProviderDescriptor {
    ProviderDescriptor {
        name: name.to_owned(),
        model: model.to_owned(),
        scores: TAGS.into_iter().zip(scores).collect(),
    }
}

fn providers() -> Vec<ProviderDescriptor> {
    vec![
        descriptor(
            "claude",
            "model-a",
            [0.85, 0.9, 0.9, 0.9, 0.9, 0.55, 0.4, 0.9, 0.8],
        ),
        descriptor(
            "deepseek",
            "model-b",
            [0.9, 0.0, 0.85, 0.75, 0.5, 0.5, 0.9, 0.8, 0.6],
        ),
        descriptor(
            "groq",
            "model-c",
            [0.3, 0.0, 0.6, 0.7, 0.5, 0.98, 0.85, 0.55, 0.4],
        ),
    ]
}

fn assigner(providers: Vec<ProviderDescriptor>) -> ProviderAssigner {
    ProviderAssigner::new(providers, Rc::new(|_| true), None)
}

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

/// `assignNode(node).assignedProvider`.
fn assigned(assigner: &ProviderAssigner, node: TaggedGoalNode) -> Option<String> {
    assigner
        .assign_nodes(&[node], DEFAULT_DIVERSITY_CAP, None)
        .unwrap()
        .remove(0)
        .assigned_provider
}

#[test]
fn assigns_best_provider_for_reasoning_code_gen_task() {
    let node = tagged(
        "g1",
        "Analyze auth flow",
        &[Reasoning, CodeGen],
        Preference::Quality,
    );
    let provider = assigned(&assigner(providers()), node).unwrap();
    assert!(["claude", "deepseek"].contains(&provider.as_str()));
}

#[test]
fn eliminates_providers_missing_vision() {
    let node = tagged(
        "g2",
        "Process image",
        &[Vision, CodeGen],
        Preference::Quality,
    );
    assert_eq!(
        assigned(&assigner(providers()), node).as_deref(),
        Some("claude")
    );
}

#[test]
fn prefers_speed_provider_for_speed_preference() {
    let node = tagged("g3", "Quick lint", &[CodeGen], Preference::Speed);
    assert_eq!(
        assigned(&assigner(providers()), node).as_deref(),
        Some("groq")
    );
}

#[test]
fn applies_diversity_cap() {
    let nodes: Vec<TaggedGoalNode> = (0..5)
        .map(|i| {
            tagged(
                &format!("g{i}"),
                &format!("Task {i}"),
                &[CodeGen],
                Preference::Quality,
            )
        })
        .collect();
    let results = assigner(providers())
        .assign_nodes(&nodes, 0.6, None)
        .unwrap();
    let claude = results
        .iter()
        .filter(|r| r.assigned_provider.as_deref() == Some("claude"))
        .count();
    assert!(claude <= 3);
}

#[test]
fn handles_single_provider_gracefully() {
    let single = assigner(vec![providers().remove(0)]);
    let node = tagged("g1", "Anything", &[Reasoning], Preference::Cost);
    assert_eq!(assigned(&single, node).as_deref(), Some("claude"));
}

#[test]
fn returns_ranked_alternatives_for_escalation() {
    let node = tagged(
        "g1",
        "Analyze code",
        &[Reasoning, CodeGen],
        Preference::Quality,
    );
    let ranked = assigner(providers()).ranked_providers(&node);
    assert!(!ranked.is_empty());
    assert!(ranked[0].score > 0.0);
    for pair in ranked.windows(2) {
        assert!(pair[0].score >= pair[1].score);
    }
}

#[test]
fn canonicalizes_labeled_provider_descriptors_and_outcome_history() {
    let labeled = assigner(vec![
        descriptor(
            "Kimi (Moonshot)",
            "model-k",
            [0.8, 0.0, 0.85, 0.8, 0.9, 0.6, 0.7, 0.8, 0.7],
        ),
        descriptor(
            "deepseek",
            "model-b",
            [0.8, 0.0, 0.84, 0.75, 0.5, 0.5, 0.9, 0.78, 0.6],
        ),
    ]);
    let node = tagged(
        "g-history",
        "Implement code path",
        &[CodeGen],
        Preference::Quality,
    );
    labeled.record_outcome("kimi", &[CodeGen], true);
    labeled.record_outcome("Kimi (Moonshot)", &[CodeGen], true);

    let ranked = labeled.ranked_providers(&node);
    assert_eq!(ranked[0].provider_name, "kimi");
    assert!(!ranked.iter().any(|e| e.provider_name == "Kimi (Moonshot)"));
}
