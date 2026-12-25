//! `agents/multi/delegation/delegation-types.ts`.

use std::sync::LazyLock;

use sb_js::JsString;

use crate::agent_core::control::budget::BudgetSlice;
use crate::agents::multi::agent_types::AgentId;
use crate::agents::supervisor::supervisor_types::WorkerRunResult;
use crate::agents::tools::tool_core_interface::ToolContext;
use crate::str_union::str_union;

pub use crate::config::subsystem_config_types::{
    DelegationConfig, DelegationTypeConfig, ModelTier,
};

str_union!(DelegationMode {
    Sync = "sync",
    Async = "async",
});

/// Request from a parent agent to delegate a task.
#[derive(Clone)]
pub struct DelegationRequest {
    pub r#type: String,
    pub task: JsString,
    pub context: Option<JsString>,
    pub parent_agent_id: AgentId,
    pub depth: f64,
    pub mode: DelegationMode,
    pub tool_context: ToolContext,
    /// The share of the calling run's budget this sub-agent may spend. Absent: the manager
    /// carves the whole remaining parent budget.
    pub budget_slice: Option<BudgetSlice>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DelegationResult {
    pub content: JsString,
    pub worker_result: Option<WorkerRunResult>,
    pub metadata: DelegationResultMetadata,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DelegationResultMetadata {
    pub model: String,
    pub tier: ModelTier,
    pub cost_usd: f64,
    pub duration_ms: f64,
    pub tools_used: Vec<String>,
    pub escalated: bool,
    pub escalated_from: Option<ModelTier>,
    /// What the workspace commit did with the sub-agent's files. Absent only when the
    /// delegation ran without a workspace lease.
    pub commit: Option<DelegationCommit>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DelegationCommit {
    pub written: f64,
    pub conflicts: Vec<String>,
    pub failed: Vec<String>,
    pub removed: Vec<String>,
    pub quarantined_under: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DelegationStartedEvent {
    pub parent_agent_id: AgentId,
    pub sub_agent_id: String,
    pub r#type: String,
    pub tier: ModelTier,
    pub model: String,
    pub depth: f64,
    pub mode: DelegationMode,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DelegationCompletedEvent {
    pub parent_agent_id: AgentId,
    pub sub_agent_id: String,
    pub r#type: String,
    pub tier: ModelTier,
    pub model: String,
    pub success: bool,
    pub duration_ms: f64,
    pub cost_usd: f64,
    pub escalated: bool,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DelegationFailedEvent {
    pub parent_agent_id: AgentId,
    pub sub_agent_id: String,
    pub r#type: String,
    pub reason: String,
    /// The tier that triggered escalation, when this failed during an escalation attempt.
    pub original_tier: Option<ModelTier>,
    pub timestamp: f64,
}

fn built_in(
    name: &str,
    tier: ModelTier,
    timeout_ms: f64,
    max_iterations: f64,
) -> DelegationTypeConfig {
    DelegationTypeConfig {
        name: name.to_owned(),
        tier,
        timeout_ms,
        max_iterations,
        system_prompt: None,
    }
}

/// Built-in delegation types.
pub static DEFAULT_DELEGATION_TYPES: LazyLock<Vec<DelegationTypeConfig>> = LazyLock::new(|| {
    vec![
        built_in("code_review", ModelTier::Cheap, 60_000.0, 10.0),
        built_in("documentation", ModelTier::Cheap, 45_000.0, 8.0),
        built_in("analysis", ModelTier::Standard, 180_000.0, 15.0),
        built_in("implementation", ModelTier::Standard, 120_000.0, 20.0),
    ]
});

/// Tier upgrades. Local is excluded: local models cannot escalate.
pub const ESCALATION_CHAIN: [ModelTier; 3] =
    [ModelTier::Cheap, ModelTier::Standard, ModelTier::Premium];
