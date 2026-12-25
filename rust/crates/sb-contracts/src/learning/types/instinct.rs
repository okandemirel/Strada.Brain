//! Instincts, their context conditions, feedback and lifecycle events.

use sb_js::JsString;
use sb_js::json::Object;

use super::{ContextConditionId, InstinctId, TrajectoryId};
use crate::open_union::open_union;
use crate::str_union::str_union;

open_union!(InstinctType {
    ErrorFix = "error_fix",
    ErrorPattern = "error_pattern",
    ToolUsage = "tool_usage",
    Correction = "correction",
    Verification = "verification",
    Optimization = "optimization",
    ToolChain = "tool_chain",
    WorkflowPattern = "workflow_pattern",
    UserTeaching = "user_teaching",
    Seed = "seed",
});

open_union!(InstinctStatus {
    Proposed = "proposed",
    Active = "active",
    Permanent = "permanent",
    Deprecated = "deprecated",
    Evolved = "evolved",
    Quarantined = "quarantined",
});

/// Confidence level thresholds.
#[allow(non_snake_case)]
pub mod CONFIDENCE_THRESHOLDS {
    pub const PROPOSED: f64 = 0.0;
    pub const ACTIVE: f64 = 0.7;
    pub const DEPRECATED: f64 = 0.3;
    pub const EVOLUTION: f64 = 0.9;
    pub const SIMILAR: f64 = 0.85;
    pub const AUTO_EVOLVE: f64 = 0.95;
    /// Also the most a new instinct starts with.
    pub const MAX_INITIAL: f64 = 0.5;

    pub const ENTRIES: [(&str, f64); 7] = [
        ("PROPOSED", PROPOSED),
        ("ACTIVE", ACTIVE),
        ("DEPRECATED", DEPRECATED),
        ("EVOLUTION", EVOLUTION),
        ("SIMILAR", SIMILAR),
        ("AUTO_EVOLVE", AUTO_EVOLVE),
        ("MAX_INITIAL", MAX_INITIAL),
    ];
}

open_union!(ContextConditionType {
    FileType = "file_type",
    ErrorCode = "error_code",
    ToolName = "tool_name",
    CommandType = "command_type",
    Language = "language",
    ProjectType = "project_type",
    Custom = "custom",
});

open_union!(MatchMode {
    Include = "include",
    Exclude = "exclude",
    Regex = "regex",
    Fuzzy = "fuzzy",
});

#[derive(Clone, Debug, PartialEq)]
pub struct ContextCondition {
    pub id: ContextConditionId,
    pub r#type: ContextConditionType,
    pub value: JsString,
    pub r#match: MatchMode,
    /// Default 1.
    pub weight: Option<f64>,
    pub description: Option<JsString>,
    pub read_from: Object,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct InstinctStats {
    pub times_suggested: f64,
    pub times_applied: f64,
    pub times_failed: f64,
    pub success_rate: f64,
    pub average_execution_ms: f64,
    pub first_applied_at: Option<f64>,
    pub last_applied_at: Option<f64>,
    pub read_from: Object,
}

/// An atomic learned pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct Instinct {
    pub id: InstinctId,
    pub name: JsString,
    pub r#type: InstinctType,
    pub status: InstinctStatus,
    pub confidence: f64,
    pub trigger_pattern: JsString,
    pub action: JsString,
    pub context_conditions: Vec<ContextCondition>,
    pub stats: InstinctStats,
    pub created_at: f64,
    pub updated_at: f64,
    pub evolved_to: Option<InstinctId>,
    pub source_trajectory_ids: Vec<TrajectoryId>,
    pub tags: Vec<JsString>,
    pub embedding: Option<Vec<f64>>,
    pub bayesian_alpha: Option<f64>,
    pub bayesian_beta: Option<f64>,
    pub cooling_started_at: Option<f64>,
    pub cooling_failures: Option<f64>,
    pub origin_session_id: Option<String>,
    pub origin_boot_count: Option<f64>,
    pub cross_session_hit_count: Option<f64>,
    pub migrated_at: Option<f64>,
    pub factor_recency: Option<f64>,
    pub factor_consistency: Option<f64>,
    pub factor_scope_breadth: Option<f64>,
    pub factor_user_validation: Option<f64>,
    pub factor_cross_session: Option<f64>,
    pub trust_level: Option<TrustLevel>,
    pub seed: Option<bool>,
    pub scope_type: Option<ScopeType>,
    /// Owner of a user-scoped instinct.
    pub user_id: Option<String>,
}

str_union!(InterventionTier {
    Passive = "passive",
    Suggest = "suggest",
    Warn = "warn",
    Auto = "auto",
});

open_union!(TrustLevel {
    New = "new",
    SuggestOnly = "suggest_only",
    WarnEnabled = "warn_enabled",
    AutoEnabled = "auto_enabled",
});

open_union!(ScopeType {
    User = "user",
    Project = "project",
    Global = "global",
});

str_union!(FeedbackSource {
    NaturalLanguage = "natural_language",
    FileHeuristic = "file_heuristic",
    Reaction = "reaction",
    Button = "button",
});

#[derive(Clone, Debug, PartialEq)]
pub struct CorrectionRecord {
    pub original: JsString,
    pub corrected: JsString,
    pub source: FeedbackSource,
    pub user_id: Option<String>,
    pub instinct_ids: Option<Vec<String>>,
}

/// An instinct moved between statuses.
#[derive(Clone, Debug, PartialEq)]
pub struct InstinctLifecycleEvent {
    pub instinct: Instinct,
    pub from_status: InstinctStatus,
    pub to_status: InstinctStatus,
    pub reason: JsString,
    pub timestamp: f64,
}

/// An instinct was promoted in scope.
#[derive(Clone, Debug, PartialEq)]
pub struct InstinctScopeEvent {
    pub instinct: Instinct,
    pub project_path: String,
    pub promoted_to_universal: bool,
    pub distinct_project_count: f64,
    pub timestamp: f64,
}

/// Duplicate instincts were merged.
#[derive(Clone, Debug, PartialEq)]
pub struct InstinctMergedEvent {
    pub winner: Instinct,
    pub loser_id: InstinctId,
    pub reason: JsString,
    pub timestamp: f64,
}

/// An instinct was filtered out by its age.
#[derive(Clone, Debug, PartialEq)]
pub struct InstinctAgeExpiredEvent {
    pub instinct_id: InstinctId,
    pub age_days: f64,
    pub max_age_days: f64,
    pub timestamp: f64,
}
