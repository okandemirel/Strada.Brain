//! Solutions, evolution proposals and runtime self-improvement artifacts.

use sb_js::JsString;
use sb_js::json::Object;

use super::{
    ErrorPatternId, EvolutionProposalId, InstinctId, RuntimeArtifactId, SolutionId, TrajectoryId,
};
use crate::open_union::open_union;

open_union!(SolutionType {
    Code = "code",
    Command = "command",
    Config = "config",
    Workflow = "workflow",
    Explanation = "explanation",
});

/// A recorded solution to an error.
#[derive(Clone, Debug, PartialEq)]
pub struct Solution {
    pub id: SolutionId,
    pub error_pattern_id: Option<ErrorPatternId>,
    pub r#type: SolutionType,
    pub description: JsString,
    pub action: JsString,
    pub success_count: f64,
    pub total_attempts: f64,
    pub success_rate: f64,
    pub created_at: f64,
    pub last_used: Option<f64>,
    pub source_instinct_id: Option<InstinctId>,
}

open_union!(EvolutionTarget {
    Skill = "skill",
    Command = "command",
    Agent = "agent",
    Workflow = "workflow",
    KnowledgePatch = "knowledge_patch",
});

open_union!(EvolutionStatus {
    Pending = "pending",
    Approved = "approved",
    Rejected = "rejected",
    Implemented = "implemented",
    Cancelled = "cancelled",
});

#[derive(Clone, Debug, PartialEq)]
pub struct EvolutionProposal {
    pub id: EvolutionProposalId,
    pub instinct_id: InstinctId,
    pub target_type: EvolutionTarget,
    pub name: JsString,
    pub description: JsString,
    pub confidence: f64,
    pub implementation: Option<JsString>,
    pub status: EvolutionStatus,
    pub proposed_at: f64,
    pub decided_at: Option<f64>,
    pub decided_by: Option<String>,
    pub rejection_reason: Option<JsString>,
    pub estimated_impact: Option<f64>,
    pub affected_trajectory_ids: Vec<TrajectoryId>,
}

open_union!(RuntimeArtifactKind {
    Skill = "skill",
    Workflow = "workflow",
    KnowledgePatch = "knowledge_patch",
});

open_union!(RuntimeArtifactState {
    Shadow = "shadow",
    Active = "active",
    Retired = "retired",
    Rejected = "rejected",
});

open_union!(ArtifactEvaluationVerdict {
    Clean = "clean",
    Retry = "retry",
    Failure = "failure",
});

#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeArtifactEvaluationRecord {
    pub verdict: ArtifactEvaluationVerdict,
    pub blocker: bool,
    pub timestamp: f64,
    pub read_from: Object,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuntimeArtifactStats {
    pub shadow_sample_count: f64,
    /// Shadow evaluations in which the guidance was actually presented.
    pub exposure_count: Option<f64>,
    pub exposed_clean_count: Option<f64>,
    pub active_use_count: f64,
    pub clean_count: f64,
    pub retry_count: f64,
    pub failure_count: f64,
    pub blocker_count: f64,
    pub harmful_count: f64,
    pub last_verdict: Option<ArtifactEvaluationVerdict>,
    pub last_evaluated_at: Option<f64>,
    pub last_failure_fingerprint: Option<JsString>,
    pub recent_evaluations: Vec<RuntimeArtifactEvaluationRecord>,
    /// Fingerprint to count.
    pub regression_fingerprints: Object,
    pub read_from: Object,
}

open_union!(
    /// Who may be shown an artifact's guidance.
    RuntimeArtifactOwnerScope {
        Public = "public",
        User = "user",
        Unknown = "unknown",
    }
);

#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeArtifact {
    pub id: RuntimeArtifactId,
    pub kind: RuntimeArtifactKind,
    pub state: RuntimeArtifactState,
    pub name: JsString,
    pub description: JsString,
    pub guidance: JsString,
    /// Each a `TaskType`, held as its text: a row is read without looking at it.
    pub task_types: Vec<String>,
    pub task_patterns: Vec<JsString>,
    pub project_world_fingerprint: Option<String>,
    pub required_tool_names: Vec<String>,
    pub required_capabilities: Vec<String>,
    pub source_instinct_ids: Vec<InstinctId>,
    pub source_trajectory_ids: Vec<TrajectoryId>,
    pub stats: RuntimeArtifactStats,
    pub shadow_activated_at: Option<f64>,
    pub promoted_at: Option<f64>,
    pub rejected_at: Option<f64>,
    pub retired_at: Option<f64>,
    pub last_state_reason: Option<JsString>,
    /// Absent on a legacy row, which reads as unknown.
    pub owner_scope: Option<RuntimeArtifactOwnerScope>,
    pub owner_user_id: Option<String>,
    /// Instinct id to its evidence count when the artifact was closed.
    pub source_evidence_at_close: Option<Object>,
    pub created_at: f64,
    pub updated_at: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeArtifactMatch {
    pub artifact: RuntimeArtifact,
    pub match_score: f64,
    pub task_type_matched: bool,
    pub project_world_matched: bool,
    pub tool_coverage: f64,
    pub keyword_coverage: f64,
    pub required_tools_satisfied: bool,
    pub usable_for_execution_guidance: bool,
}
