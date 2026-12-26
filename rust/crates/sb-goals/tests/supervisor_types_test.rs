//! `supervisor/__tests__/supervisor-types.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_contracts::config::subsystem_config_types::{ComplexityThreshold, VerificationMode};
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, CapabilityTag, NodeResult, NodeStatus, Preference,
    SupervisorConfig,
};

#[test]
fn capability_profile_has_required_fields() {
    let profile = CapabilityProfile {
        primary: vec![CapabilityTag::Reasoning, CapabilityTag::CodeGen],
        preference: Preference::Quality,
        confidence: 0.9,
        source: CapabilitySource::Heuristic,
    };
    assert!(profile.primary.contains(&CapabilityTag::Reasoning));
    assert!(profile.confidence >= 0.0);
    assert!(profile.confidence <= 1.0);
}

#[test]
fn node_result_captures_execution_outcome() {
    let result = NodeResult {
        node_id: "goal_1".to_owned(),
        status: NodeStatus::Ok,
        output: "DB schema created".into(),
        blocked_reason: None,
        artifacts: Vec::new(),
        tool_results: Vec::new(),
        provider: "alpha".to_owned(),
        model: "alpha-large".to_owned(),
        cost: 0.003,
        duration: 12000.0,
        terminal_key: None,
        infrastructure_fault: None,
    };
    assert_eq!(result.status, NodeStatus::Ok);
}

#[test]
fn supervisor_config_has_defaults() {
    let config = SupervisorConfig {
        enabled: true,
        complexity_threshold: ComplexityThreshold::Complex,
        max_parallel_nodes: 4.0,
        node_timeout_ms: 120_000.0,
        verification_mode: VerificationMode::CriticalOnly,
        verification_budget_pct: 15.0,
        triage_provider: "alpha".to_owned(),
        max_failure_budget: 3.0,
        diversity_cap: 0.6,
    };
    assert_eq!(config.max_parallel_nodes, 4.0);
}

#[test]
fn capability_tag_union_covers_all_values() {
    let tags: Vec<&str> = [
        CapabilityTag::Reasoning,
        CapabilityTag::Vision,
        CapabilityTag::CodeGen,
        CapabilityTag::ToolUse,
        CapabilityTag::LongContext,
        CapabilityTag::Speed,
        CapabilityTag::Cost,
        CapabilityTag::Quality,
        CapabilityTag::Creative,
    ]
    .iter()
    .map(|t| t.as_str())
    .collect();
    assert_eq!(tags.len(), 9);
    assert_eq!(
        tags,
        [
            "reasoning",
            "vision",
            "code-gen",
            "tool-use",
            "long-context",
            "speed",
            "cost",
            "quality",
            "creative",
        ]
    );
}
