//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct TrajectoryProcessingMetadata {
    pub processed_at: f64,
    pub insights_generated: f64,
    pub patterns_detected: Vec<String>,
}

#[derive(Clone)]
pub struct Trajectory {
    pub id: String,
    pub session_id: String,
    pub chat_id: Option<String>,
    pub task_run_id: Option<String>,
    pub user_id: Option<String>,
    pub project_id: Option<String>,
    pub task_description: String,
    pub steps: Vec<crate::learning_types::TrajectoryStep>,
    pub outcome: crate::learning_types::TrajectoryOutcome,
    pub applied_instinct_ids: Vec<String>,
    pub created_at: f64,
    pub processed: bool,
    pub processing_metadata: Option<crate::learning_types::TrajectoryProcessingMetadata>,
}

#[derive(Clone)]
pub struct TrajectoryStep {
    pub step_number: f64,
    pub tool_name: String,
    pub input: crate::types::index::JsonObject,
    pub result: crate::learning_types::TrajectoryStepResult,
    pub timestamp: f64,
    pub duration_ms: f64,
    pub applied_instinct_id: Option<String>,
    pub context: Option<crate::types::index::JsonObject>,
}

#[derive(Clone)]
pub struct TrajectoryOutcome {
    pub success: bool,
    pub final_output: Option<String>,
    pub total_steps: f64,
    pub had_errors: bool,
    pub error_count: f64,
    pub duration_ms: f64,
    pub completion_rate: f64,
    pub replay_context: Option<crate::learning_types::TrajectoryReplayContext>,
}

#[derive(Clone)]
pub struct PatternMatch {
    pub id: String,
    pub r#type: crate::learning_types::MatchType,
    pub confidence: f64,
    pub relevance: f64,
    pub instinct: Option<crate::learning_types::Instinct>,
    pub error_pattern: Option<crate::learning_types::ErrorPattern>,
    pub match_reason: String,
    pub matched_fields: Vec<String>,
    pub priority: f64,
}

#[derive(Clone)]
pub enum TrajectoryStepResult {
    Success(Box<crate::learning_types::TrajectoryStepResultSuccess>),
    Error(Box<crate::learning_types::TrajectoryStepResultError>),
    Cancelled(Box<crate::learning_types::TrajectoryStepResultCancelled>),
    Timeout(Box<crate::learning_types::TrajectoryStepResultTimeout>),
}

#[derive(Clone)]
pub struct TrajectoryStepResultSuccess {
    pub kind: String,
    pub output: String,
    pub data: Option<crate::types::index::JsonObject>,
}

#[derive(Clone)]
pub struct TrajectoryStepResultError {
    pub kind: String,
    pub error: crate::learning_types::ErrorDetails,
}

#[derive(Clone)]
pub struct TrajectoryStepResultCancelled {
    pub kind: String,
    pub reason: Option<String>,
}

#[derive(Clone)]
pub struct TrajectoryStepResultTimeout {
    pub kind: String,
    pub limit_ms: f64,
}

#[derive(Clone)]
pub struct TrajectoryReplayContext {
    pub project_world_fingerprint: Option<String>,
    pub project_world_summary: Option<String>,
    pub branch_summary: Option<String>,
    pub verifier_summary: Option<String>,
    pub learned_insights: Option<Vec<String>>,
    pub phase_telemetry: Option<Vec<crate::learning_types::TrajectoryPhaseReplay>>,
}

#[derive(Clone)]
pub enum MatchType {
    Exact,
    Fuzzy,
    Contextual,
    ErrorCode,
    Semantic,
}

#[derive(Clone)]
pub struct Instinct {
    pub id: String,
    pub name: String,
    pub r#type: crate::learning_types::InstinctType,
    pub status: crate::learning_types::InstinctStatus,
    pub confidence: f64,
    pub trigger_pattern: String,
    pub action: String,
    pub context_conditions: Vec<crate::learning_types::ContextCondition>,
    pub stats: crate::learning_types::InstinctStats,
    pub created_at: f64,
    pub updated_at: f64,
    pub evolved_to: Option<String>,
    pub source_trajectory_ids: Vec<String>,
    pub tags: Vec<String>,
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
    pub trust_level: Option<crate::learning_types::TrustLevel>,
    pub seed: Option<bool>,
    pub scope_type: Option<crate::learning_types::ScopeType>,
    pub user_id: Option<String>,
}

#[derive(Clone)]
pub struct ErrorPattern {
    pub id: String,
    pub name: String,
    pub category: crate::learning_types::ErrorCategory,
    pub code_pattern: Option<String>,
    pub message_pattern: String,
    pub stack_pattern: Option<String>,
    pub file_patterns: Vec<String>,
    pub tool_patterns: Option<Vec<String>>,
    pub occurrence_count: f64,
    pub solution_instinct_id: Option<String>,
    pub first_seen: f64,
    pub last_seen: f64,
    pub average_resolution_ms: Option<f64>,
    pub is_active: bool,
}

#[derive(Clone)]
pub struct ErrorDetails {
    pub code: Option<String>,
    pub category: crate::learning_types::ErrorCategory,
    pub message: String,
    pub file: Option<String>,
    pub line: Option<f64>,
    pub stack_trace: Option<String>,
    pub suggested_fixes: Option<Vec<String>>,
}

#[derive(Clone)]
pub struct TrajectoryPhaseReplay {
    pub phase: crate::agent_core::routing::routing_types::ExecutionPhase,
    pub role: crate::agent_core::routing::routing_types::ExecutionRole,
    pub provider: String,
    pub model: Option<String>,
    pub source: crate::agent_core::routing::routing_types::ExecutionTraceSource,
    pub status: Option<crate::agent_core::routing::routing_types::PhaseOutcomeStatus>,
    pub verifier_decision: Option<crate::agent_core::routing::routing_types::VerifierDecision>,
    pub phase_verdict: Option<crate::agent_core::routing::routing_types::PhaseVerdict>,
    pub phase_verdict_score: Option<f64>,
    pub retry_count: Option<f64>,
    pub rollback_depth: Option<f64>,
    pub timestamp: f64,
}

#[derive(Clone)]
pub enum InstinctType {
    ErrorFix,
    ErrorPattern,
    ToolUsage,
    Correction,
    Verification,
    Optimization,
    ToolChain,
    WorkflowPattern,
    UserTeaching,
    Seed,
}

#[derive(Clone)]
pub enum InstinctStatus {
    Proposed,
    Active,
    Permanent,
    Deprecated,
    Evolved,
    Quarantined,
}

#[derive(Clone)]
pub struct ContextCondition {
    pub id: String,
    pub r#type: crate::learning_types::ContextConditionType,
    pub value: String,
    pub r#match: crate::learning_types::MatchMode,
    pub weight: Option<f64>,
    pub description: Option<String>,
}

#[derive(Clone)]
pub struct InstinctStats {
    pub times_suggested: f64,
    pub times_applied: f64,
    pub times_failed: f64,
    pub success_rate: f64,
    pub average_execution_ms: f64,
    pub first_applied_at: Option<f64>,
    pub last_applied_at: Option<f64>,
}

#[derive(Clone)]
pub enum TrustLevel {
    New,
    SuggestOnly,
    WarnEnabled,
    AutoEnabled,
}

#[derive(Clone)]
pub enum ScopeType {
    User,
    Project,
    Global,
}

#[derive(Clone)]
pub enum ErrorCategory {
    Network,
    Validation,
    Unknown,
    Timeout,
    Syntax,
    Runtime,
    Logic,
    Permission,
    Resource,
}

#[derive(Clone)]
pub enum ContextConditionType {
    Custom,
    ErrorCode,
    FileType,
    ToolName,
    CommandType,
    Language,
    ProjectType,
}

#[derive(Clone)]
pub enum MatchMode {
    Fuzzy,
    Include,
    Exclude,
    Regex,
}
