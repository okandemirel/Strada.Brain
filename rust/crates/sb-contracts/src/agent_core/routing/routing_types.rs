//! `agent-core/routing/routing-types.ts`.

use sb_js::JsString;

use crate::str_union::str_union;

str_union!(TaskType {
    Planning = "planning",
    CodeGeneration = "code-generation",
    CodeReview = "code-review",
    SimpleQuestion = "simple-question",
    Conversational = "conversational",
    Analysis = "analysis",
    Refactoring = "refactoring",
    DestructiveOperation = "destructive-operation",
    Debugging = "debugging",
});
str_union!(TaskComplexity {
    Trivial = "trivial",
    Simple = "simple",
    Moderate = "moderate",
    Complex = "complex",
});
str_union!(TaskCriticality {
    Low = "low",
    Medium = "medium",
    High = "high",
    Critical = "critical",
});
str_union!(RoutingPreset {
    Budget = "budget",
    Balanced = "balanced",
    Performance = "performance",
});
str_union!(ExecutionRole {
    Planner = "planner",
    Executor = "executor",
    Reviewer = "reviewer",
    Synthesizer = "synthesizer",
});
str_union!(ExecutionPhase {
    Planning = "planning",
    Executing = "executing",
    Reflecting = "reflecting",
    Replanning = "replanning",
    Synthesis = "synthesis",
    ClarificationReview = "clarification-review",
    CompletionReview = "completion-review",
    VisibilityReview = "visibility-review",
    ConsensusReview = "consensus-review",
    ShellReview = "shell-review",
});
str_union!(ExecutionTraceSource {
    SupervisorStrategy = "supervisor-strategy",
    ToolTurnAffinity = "tool-turn-affinity",
    Synthesis = "synthesis",
    ClarificationReview = "clarification-review",
    CompletionReview = "completion-review",
    VisibilityReview = "visibility-review",
    ConsensusReview = "consensus-review",
    ShellReview = "shell-review",
});
str_union!(PhaseOutcomeStatus {
    Approved = "approved",
    Continued = "continued",
    Replanned = "replanned",
    Blocked = "blocked",
    Failed = "failed",
});
str_union!(VerifierDecision {
    Approve = "approve",
    Continue = "continue",
    Replan = "replan",
});
str_union!(PhaseVerdict {
    Clean = "clean",
    Retry = "retry",
    Failure = "failure",
});
str_union!(ConsensusStrategy {
    Review = "review",
    ReExecute = "re-execute",
    Skip = "skip",
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskClassification {
    pub r#type: TaskType,
    pub complexity: TaskComplexity,
    pub criticality: TaskCriticality,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoutingWeights {
    pub cost_weight: f64,
    pub capability_weight: f64,
    pub speed_weight: f64,
    pub diversity_weight: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RoutingDecision {
    pub provider: String,
    /// Named when model selection substituted one; otherwise the seat's own.
    pub model: Option<String>,
    pub reason: String,
    pub task: TaskClassification,
    pub timestamp: f64,
    pub identity_key: Option<String>,
    /// Belongs to no one chat: every chat's view lists it.
    pub shared: Option<bool>,
    pub catalog_signal: Option<RoutingCatalogSignal>,
    pub replay_signal: Option<RoutingReplaySignal>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoutingCatalogSignal {
    pub freshness_score: f64,
    pub alignment_score: f64,
    pub stale: bool,
    pub updated_at: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoutingReplaySignal {
    pub phase: ExecutionPhase,
    pub score: f64,
    pub sample_size: f64,
    pub same_world_matches: f64,
    pub verdict_sample_size: f64,
    pub verdict_score: f64,
    pub latest_timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderRoutingDecision {
    pub provider: String,
    pub model: String,
    pub reason: String,
    pub timestamp: f64,
    pub assignment_version: f64,
    pub catalog: RoutingCatalogState,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoutingCatalogState {
    pub stale: bool,
    pub degraded: bool,
    pub freshness_score: f64,
    pub alignment_score: f64,
    pub updated_at: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExecutionTrace {
    pub provider: String,
    pub model: Option<String>,
    /// A fallback chain carried the call and named no member: `model` is only the pick.
    pub model_unconfirmed: Option<bool>,
    pub role: ExecutionRole,
    pub phase: ExecutionPhase,
    pub source: ExecutionTraceSource,
    pub reason: String,
    pub task: TaskClassification,
    pub timestamp: f64,
    pub identity_key: Option<String>,
    pub chat_id: Option<String>,
    pub task_run_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhaseOutcomeTelemetry {
    pub verifier_decision: Option<VerifierDecision>,
    pub phase_verdict: Option<PhaseVerdict>,
    pub phase_verdict_score: Option<f64>,
    pub retry_count: Option<f64>,
    pub rollback_depth: Option<f64>,
    pub failure_fingerprint: Option<String>,
    pub project_world_fingerprint: Option<String>,
    pub input_tokens: Option<f64>,
    pub output_tokens: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PhaseOutcome {
    pub provider: String,
    pub model: Option<String>,
    /// As on [`ExecutionTrace`].
    pub model_unconfirmed: Option<bool>,
    pub role: ExecutionRole,
    pub phase: ExecutionPhase,
    pub source: ExecutionTraceSource,
    pub status: PhaseOutcomeStatus,
    pub reason: JsString,
    pub task: TaskClassification,
    pub timestamp: f64,
    pub identity_key: Option<String>,
    pub chat_id: Option<String>,
    pub task_run_id: Option<String>,
    pub telemetry: Option<PhaseOutcomeTelemetry>,
    /// The run stopped to wait for the owner: it says nothing about the model's work.
    pub awaits_owner: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PhaseScore {
    pub provider: String,
    pub role: ExecutionRole,
    pub phase: ExecutionPhase,
    pub sample_size: f64,
    pub score: f64,
    pub approved_count: f64,
    pub continued_count: f64,
    pub replanned_count: f64,
    pub blocked_count: f64,
    pub failed_count: f64,
    pub verifier_sample_size: f64,
    pub verifier_clean_rate: f64,
    pub verdict_sample_size: f64,
    pub verdict_score: f64,
    pub rollback_rate: f64,
    pub avg_retry_count: f64,
    pub avg_token_cost: f64,
    pub repeated_failure_count: f64,
    pub repeated_world_context_count: f64,
    pub latest_timestamp: f64,
    pub latest_reason: JsString,
    pub identity_key: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OriginalOutput {
    pub text: Option<JsString>,
    pub tool_calls: Option<Vec<OriginalToolCall>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OriginalToolCall {
    pub name: String,
    /// Whatever the provider answered as the arguments.
    pub input: sb_js::json::Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConsensusResult {
    pub agreed: bool,
    pub strategy: ConsensusStrategy,
    pub original_provider: String,
    pub review_provider: Option<String>,
    pub reasoning: Option<JsString>,
    /// What the reviewer's own calls consumed, one entry per call.
    pub usages: Option<Vec<ConsensusUsageEntry>>,
    /// Set when no verdict came back: the reviewer's call threw or timed out.
    pub unanswered: Option<ConsensusUnanswered>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConsensusUnanswered {
    pub error: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConsensusUsageEntry {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub cache_creation_input_tokens: Option<f64>,
    pub cache_read_input_tokens: Option<f64>,
}
