//! `supervisor/assigner-liveness.test.ts`: a provider that dies mid-run stops receiving work.

#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::goals::types::{GoalNode, GoalStatus};
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, CapabilityTag, Preference, TaggedGoalNode,
};
use sb_orchestrate::supervisor::provider_assigner::{
    DEFAULT_DIVERSITY_CAP, Liveness, ProviderAssigner, ProviderDescriptor,
};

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

fn assigner(is_live: Liveness) -> ProviderAssigner {
    ProviderAssigner::new(
        vec![descriptor("opencode"), descriptor("kimi")],
        is_live,
        None,
    )
}

fn nodes() -> Vec<TaggedGoalNode> {
    vec![
        work("n1", "write the invoice parser"),
        work("n2", "write the shipping-rate table"),
        work("n3", "write the scoring service"),
    ]
}

#[test]
fn gives_nothing_to_a_provider_that_is_not_live_right_now() {
    let assigner = assigner(Rc::new(|name| name != "kimi"));
    assert!(!assigned_names(&assigner, &nodes()).contains(&"kimi".to_owned()));
}

#[test]
fn asks_again_for_every_assignment_not_once_at_construction() {
    let kimi_live = Rc::new(Cell::new(true));
    let live = kimi_live.clone();
    let assigner = assigner(Rc::new(move |name| name != "kimi" || live.get()));
    assigned_names(&assigner, &nodes());
    kimi_live.set(false);
    assert!(!assigned_names(&assigner, &nodes()).contains(&"kimi".to_owned()));
}

#[test]
fn still_assigns_when_every_provider_is_live() {
    let assigner = assigner(Rc::new(|_| true));
    assert!(
        assigned_names(&assigner, &nodes())
            .iter()
            .any(|n| n != "(none)")
    );
}
