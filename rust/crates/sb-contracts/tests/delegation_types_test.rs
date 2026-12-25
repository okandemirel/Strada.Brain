//! `src/agents/multi/delegation/delegation-types.test.ts`. The status list went with its type;
//! the config schema cases belong to the unit that ports `config/config.ts`.

#![allow(clippy::unwrap_used)]

use sb_contracts::agents::multi::agent_types::create_agent_id;
use sb_contracts::agents::multi::delegation::delegation_types::*;
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::config::subsystem_config_types::DelegationVerbosity;
use sb_contracts::types::index::now;

fn built_in(name: &str) -> &'static DelegationTypeConfig {
    DEFAULT_DELEGATION_TYPES
        .iter()
        .find(|t| t.name == name)
        .unwrap()
}

fn check(name: &str, tier: ModelTier, timeout_ms: f64, max_iterations: f64) {
    let found = built_in(name);
    assert_eq!(found.tier, tier);
    assert_eq!(found.timeout_ms, timeout_ms);
    assert_eq!(found.max_iterations, max_iterations);
}

#[test]
fn accepts_only_valid_tier_values() {
    let tiers: Vec<&str> = ModelTier::ALL.iter().map(|t| t.as_str()).collect();
    assert_eq!(tiers, ["local", "cheap", "standard", "premium"]);
}

#[test]
fn contains_4_built_in_types() {
    assert_eq!(DEFAULT_DELEGATION_TYPES.len(), 4);
}

#[test]
fn has_code_review_with_tier_cheap() {
    check("code_review", ModelTier::Cheap, 60_000.0, 10.0);
}

#[test]
fn has_documentation_with_tier_cheap() {
    check("documentation", ModelTier::Cheap, 45_000.0, 8.0);
}

#[test]
fn has_analysis_with_tier_standard() {
    check("analysis", ModelTier::Standard, 180_000.0, 15.0);
}

#[test]
fn has_implementation_with_tier_standard() {
    check("implementation", ModelTier::Standard, 120_000.0, 20.0);
}

#[test]
fn has_correct_order_cheap_standard_premium() {
    let chain: Vec<&str> = ESCALATION_CHAIN.iter().map(|t| t.as_str()).collect();
    assert_eq!(chain, ["cheap", "standard", "premium"]);
}

#[test]
fn excludes_local_tier() {
    assert!(!ESCALATION_CHAIN.contains(&ModelTier::Local));
}

#[test]
fn has_required_fields_name_tier_timeout_ms_max_iterations() {
    let config = DelegationTypeConfig {
        name: "test_type".to_owned(),
        tier: ModelTier::Cheap,
        timeout_ms: 30_000.0,
        max_iterations: 5.0,
        system_prompt: None,
    };
    assert_eq!(config.name, "test_type");
    assert_eq!(config.tier, ModelTier::Cheap);
    assert_eq!(config.timeout_ms, 30_000.0);
    assert_eq!(config.max_iterations, 5.0);
}

#[test]
fn accepts_optional_system_prompt() {
    let config = DelegationTypeConfig {
        system_prompt: Some("You are a code reviewer".into()),
        ..built_in("code_review").clone()
    };
    assert_eq!(
        config.system_prompt.map(|p| p.to_string_lossy()).as_deref(),
        Some("You are a code reviewer")
    );
}

#[test]
fn has_required_fields_enabled_max_depth_max_concurrent_per_parent_tiers_types_verbosity() {
    let tiers = ModelTier::ALL
        .iter()
        .map(|&t| (t, format!("provider:{t}")))
        .collect();
    let config = DelegationConfig {
        enabled: true,
        max_depth: 2.0,
        max_concurrent_per_parent: 3.0,
        tiers,
        types: DEFAULT_DELEGATION_TYPES.clone(),
        verbosity: DelegationVerbosity::Normal,
    };
    assert!(config.enabled);
    assert_eq!(config.max_depth, 2.0);
    assert_eq!(config.max_concurrent_per_parent, 3.0);
    assert_eq!(config.tiers.len(), 4);
    assert_eq!(config.types.len(), 4);
    assert_eq!(config.verbosity.as_str(), "normal");
}

fn result(metadata: DelegationResultMetadata) -> DelegationResult {
    DelegationResult {
        content: "Review complete".into(),
        worker_result: None,
        metadata,
    }
}

fn metadata() -> DelegationResultMetadata {
    DelegationResultMetadata {
        model: "deepseek-chat".to_owned(),
        tier: ModelTier::Cheap,
        cost_usd: 0.003,
        duration_ms: 5000.0,
        tools_used: vec!["read_file".to_owned(), "search".to_owned()],
        escalated: false,
        escalated_from: None,
        commit: None,
    }
}

#[test]
fn has_content_and_metadata_with_model_tier_cost_duration_tools_used() {
    let result = result(metadata());
    assert_eq!(result.content, "Review complete");
    assert_eq!(result.metadata.model, "deepseek-chat");
    assert_eq!(result.metadata.tier, ModelTier::Cheap);
    assert_eq!(result.metadata.cost_usd, 0.003);
    assert_eq!(result.metadata.duration_ms, 5000.0);
    assert_eq!(result.metadata.tools_used, ["read_file", "search"]);
    assert!(!result.metadata.escalated);
}

#[test]
fn supports_escalation_metadata() {
    let result = result(DelegationResultMetadata {
        tier: ModelTier::Standard,
        escalated: true,
        escalated_from: Some(ModelTier::Cheap),
        ..metadata()
    });
    assert!(result.metadata.escalated);
    assert_eq!(result.metadata.escalated_from, Some(ModelTier::Cheap));
}

#[test]
fn accepts_sync_and_async() {
    let modes: Vec<&str> = DelegationMode::ALL.iter().map(|m| m.as_str()).collect();
    assert_eq!(modes, ["sync", "async"]);
}

fn request(context: Option<&str>) -> DelegationRequest {
    DelegationRequest {
        r#type: "code_review".to_owned(),
        task: "Review auth module".into(),
        context: context.map(Into::into),
        parent_agent_id: create_agent_id().unwrap(),
        depth: 0.0,
        mode: DelegationMode::Sync,
        tool_context: ToolContext {
            project_path: "/test".to_owned(),
            working_directory: "/test".to_owned(),
            ..Default::default()
        },
        budget_slice: None,
    }
}

#[test]
fn has_all_required_fields() {
    let request = request(None);
    assert_eq!(request.r#type, "code_review");
    assert_eq!(request.task, "Review auth module");
    assert_eq!(request.depth, 0.0);
    assert_eq!(request.mode, DelegationMode::Sync);
}

#[test]
fn accepts_optional_context_string() {
    let request = request(Some("Focus on memory usage"));
    assert_eq!(request.context, Some("Focus on memory usage".into()));
}

#[test]
fn delegation_started_event_has_required_fields() {
    let event = DelegationStartedEvent {
        parent_agent_id: create_agent_id().unwrap(),
        sub_agent_id: "sub-1".to_owned(),
        r#type: "code_review".to_owned(),
        tier: ModelTier::Cheap,
        model: "deepseek-chat".to_owned(),
        depth: 0.0,
        mode: DelegationMode::Sync,
        timestamp: now(),
    };
    assert!(!event.parent_agent_id.is_empty());
    assert_eq!(event.sub_agent_id, "sub-1");
    assert_eq!(event.r#type, "code_review");
    assert_eq!(event.tier, ModelTier::Cheap);
}

#[test]
fn delegation_completed_event_has_required_fields() {
    let event = DelegationCompletedEvent {
        parent_agent_id: create_agent_id().unwrap(),
        sub_agent_id: "sub-1".to_owned(),
        r#type: "code_review".to_owned(),
        tier: ModelTier::Cheap,
        model: "deepseek-chat".to_owned(),
        success: true,
        duration_ms: 5000.0,
        cost_usd: 0.003,
        escalated: false,
        timestamp: now(),
    };
    assert!(event.success);
    assert_eq!(event.duration_ms, 5000.0);
    assert_eq!(event.cost_usd, 0.003);
    assert!(!event.escalated);
}

fn failed(original_tier: Option<ModelTier>) -> DelegationFailedEvent {
    DelegationFailedEvent {
        parent_agent_id: create_agent_id().unwrap(),
        sub_agent_id: "sub-1".to_owned(),
        r#type: "code_review".to_owned(),
        reason: "Model timeout".to_owned(),
        original_tier,
        timestamp: now(),
    }
}

#[test]
fn delegation_failed_event_has_required_fields() {
    assert_eq!(failed(None).reason, "Model timeout");
}

#[test]
fn delegation_failed_event_supports_optional_original_tier() {
    assert_eq!(
        failed(Some(ModelTier::Cheap)).original_tier,
        Some(ModelTier::Cheap)
    );
}
