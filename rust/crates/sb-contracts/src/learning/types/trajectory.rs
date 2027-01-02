//! Error details, trajectories and raw observations.

use sb_js::JsString;
use sb_js::json::Object;

use super::{InstinctId, ObservationId, TrajectoryId};
use crate::open_union::open_union;
use crate::types::index::JsonObject;

open_union!(ErrorCategory {
    Syntax = "syntax",
    Runtime = "runtime",
    Logic = "logic",
    Permission = "permission",
    Network = "network",
    Timeout = "timeout",
    Validation = "validation",
    Resource = "resource",
    Unknown = "unknown",
});

#[derive(Clone, Debug, PartialEq)]
pub struct ErrorDetails {
    pub code: Option<String>,
    pub category: ErrorCategory,
    pub message: JsString,
    pub file: Option<String>,
    pub line: Option<f64>,
    pub stack_trace: Option<JsString>,
    pub suggested_fixes: Option<Vec<JsString>>,
    pub read_from: Object,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TrajectoryStepResult {
    Success {
        output: JsString,
        data: Option<JsonObject>,
    },
    Error {
        error: Box<ErrorDetails>,
    },
    Cancelled {
        reason: Option<JsString>,
    },
    Timeout {
        limit_ms: f64,
    },
    /// A stored row with another `kind`, or none; the step's `read_from` holds it.
    Other {
        kind: Option<String>,
    },
}

impl TrajectoryStepResult {
    /// The `kind` member.
    pub fn kind(&self) -> Option<&str> {
        match self {
            Self::Success { .. } => Some("success"),
            Self::Error { .. } => Some("error"),
            Self::Cancelled { .. } => Some("cancelled"),
            Self::Timeout { .. } => Some("timeout"),
            Self::Other { kind } => kind.as_deref(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrajectoryStep {
    pub step_number: f64,
    pub tool_name: String,
    pub input: JsonObject,
    pub result: TrajectoryStepResult,
    pub timestamp: f64,
    pub duration_ms: f64,
    pub applied_instinct_id: Option<InstinctId>,
    pub context: Option<JsonObject>,
    pub read_from: Object,
}

/// Phase telemetry of the original task. The routing unions are held as their text: a stored
/// outcome is read back without looking at them.
#[derive(Clone, Debug, PartialEq)]
pub struct TrajectoryPhaseReplay {
    /// An `ExecutionPhase`.
    pub phase: String,
    /// An `ExecutionRole`.
    pub role: String,
    pub provider: String,
    pub model: Option<String>,
    /// An `ExecutionTraceSource`.
    pub source: String,
    /// A `PhaseOutcomeStatus`.
    pub status: Option<String>,
    /// A `VerifierDecision`.
    pub verifier_decision: Option<String>,
    /// A `PhaseVerdict`.
    pub phase_verdict: Option<String>,
    pub phase_verdict_score: Option<f64>,
    pub retry_count: Option<f64>,
    pub rollback_depth: Option<f64>,
    pub timestamp: f64,
    pub read_from: Object,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrajectoryReplayContext {
    pub project_world_fingerprint: Option<String>,
    pub project_world_summary: Option<JsString>,
    pub branch_summary: Option<JsString>,
    pub verifier_summary: Option<JsString>,
    pub learned_insights: Option<Vec<JsString>>,
    pub phase_telemetry: Option<Vec<TrajectoryPhaseReplay>>,
    pub read_from: Object,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrajectoryOutcome {
    pub success: bool,
    pub final_output: Option<JsString>,
    pub total_steps: f64,
    pub had_errors: bool,
    pub error_count: f64,
    pub duration_ms: f64,
    pub completion_rate: f64,
    pub replay_context: Option<TrajectoryReplayContext>,
    pub read_from: Object,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrajectoryProcessingMetadata {
    pub processed_at: f64,
    pub insights_generated: f64,
    pub patterns_detected: Vec<JsString>,
}

/// A recorded execution path.
#[derive(Clone, Debug, PartialEq)]
pub struct Trajectory {
    pub id: TrajectoryId,
    pub session_id: String,
    pub chat_id: Option<String>,
    pub task_run_id: Option<String>,
    /// Whose task this was, and in which project.
    pub user_id: Option<String>,
    pub project_id: Option<String>,
    pub task_description: JsString,
    pub steps: Vec<TrajectoryStep>,
    pub outcome: TrajectoryOutcome,
    pub applied_instinct_ids: Vec<InstinctId>,
    pub created_at: f64,
    pub processed: bool,
    pub processing_metadata: Option<TrajectoryProcessingMetadata>,
}

/// What replay retrieval reads of a trajectory.
#[derive(Clone, Debug, PartialEq)]
pub struct TrajectoryReplayCandidate {
    pub id: TrajectoryId,
    pub task_description: JsString,
    pub outcome: TrajectoryOutcome,
    pub created_at: f64,
}

open_union!(ObservationType {
    ToolUse = "tool_use",
    Correction = "correction",
    Error = "error",
    Success = "success",
    Feedback = "feedback",
    Verification = "verification",
});

/// A raw observation for learning.
#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub id: ObservationId,
    pub r#type: ObservationType,
    pub session_id: String,
    pub chat_id: Option<String>,
    pub tool_name: Option<String>,
    pub input: Option<sb_js::json::Value>,
    pub output: Option<JsString>,
    pub success: Option<bool>,
    pub error_details: Option<ErrorDetails>,
    pub correction: Option<JsString>,
    pub feedback: Option<JsString>,
    pub timestamp: f64,
    pub processed: bool,
    pub trajectory_id: Option<TrajectoryId>,
}
