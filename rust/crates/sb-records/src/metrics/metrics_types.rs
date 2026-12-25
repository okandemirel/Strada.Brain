//! `metrics/metrics-types.ts`.

use sb_js::JsString;
use sb_js::json::Value;

macro_rules! words {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $word:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $word),+
                }
            }

            pub fn parse(text: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|w| w.as_str() == text)
            }
        }
    };
}

words!(
    /// Three-state completion mapping from the agent's phase.
    CompletionStatus { Success = "success", Failure = "failure", Partial = "partial" }
);
words!(
    /// Task execution context type.
    TaskType { Interactive = "interactive", Background = "background", Subtask = "subtask" }
);

/// A single recorded task metric row.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskMetric {
    /// `metric_<uuid>`.
    pub id: String,
    /// Chat id serving as session identifier.
    pub session_id: String,
    /// Parent metric id of a subtask.
    pub parent_task_id: Option<String>,
    pub task_type: TaskType,
    pub task_description: JsString,
    pub completion_status: CompletionStatus,
    pub paor_iterations: f64,
    pub tool_call_count: f64,
    /// The list of instinct ids; what a row holds is what `JSON.parse` made of it.
    pub instinct_ids: Value,
    pub instinct_count: f64,
    pub started_at: f64,
    pub completed_at: f64,
    pub duration_ms: f64,
}

/// One cross-session instinct retrieval.
#[derive(Clone, Debug, PartialEq)]
pub struct RetrievalMetric {
    /// `retrieval_<uuid>`.
    pub id: String,
    pub retrieval_time_ms: f64,
    /// Candidates the store returned for this scope, before any of them was scored.
    pub candidates_loaded: f64,
    /// Of those, the ones that scored above the floor and were ranked.
    pub instincts_scanned: f64,
    /// Candidates dropped by project-scope filtering.
    pub scope_filtered: f64,
    pub insights_returned: f64,
    pub recorded_at: f64,
}

/// Aggregate over `retrieval_metrics` rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RetrievalAggregation {
    pub retrievals: f64,
    pub avg_retrieval_time_ms: f64,
    pub avg_candidates_loaded: f64,
    pub avg_instincts_scanned: f64,
    pub avg_insights_returned: f64,
}

/// Flexible filter for querying metrics.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MetricsFilter {
    pub session_id: Option<String>,
    /// Unset, an aggregation counts top-level tasks only (no `subtask` rows).
    pub task_type: Option<TaskType>,
    pub completion_status: Option<CompletionStatus>,
    pub since: Option<f64>,
    pub until: Option<f64>,
    /// Maximum rows to return (default 100).
    pub limit: Option<f64>,
}

/// Valid task types for input validation, in the set's order.
pub const VALID_TASK_TYPES: [&str; 3] = ["interactive", "background", "subtask"];

/// Valid completion statuses for input validation, in the set's order.
pub const VALID_COMPLETION_STATUSES: [&str; 3] = ["success", "failure", "partial"];

/// Instinct lifecycle status counts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LifecycleStatusCounts {
    pub permanent: f64,
    pub active: f64,
    pub cooling: f64,
    pub proposed: f64,
    pub deprecated: f64,
}

/// Weekly lifecycle trend entry.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LifecycleWeeklyTrend {
    pub week_start: f64,
    pub promoted: f64,
    pub deprecated: f64,
    pub cooling_started: f64,
    pub cooling_recovered: f64,
}

/// Lifecycle data for instinct library health.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LifecycleData {
    pub status_counts: LifecycleStatusCounts,
    pub weekly_trends: Vec<LifecycleWeeklyTrend>,
}

/// Aggregated metrics computed from filtered rows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MetricsAggregation {
    pub total_tasks: f64,
    pub success_count: f64,
    pub failure_count: f64,
    pub partial_count: f64,
    /// success / total (0-1).
    pub completion_rate: f64,
    pub avg_iterations: f64,
    pub avg_tool_calls: f64,
    pub tasks_with_instincts: f64,
    /// Percentage of tasks with instinct guidance (0-100).
    pub instinct_reuse_pct: f64,
    pub avg_instincts_per_informed_task: f64,
    /// Added by a consumer; the storage gives none.
    pub lifecycle: Option<LifecycleData>,
}

/// Per-instinct usage and success statistics.
#[derive(Clone, Debug, PartialEq)]
pub struct InstinctLeaderboardEntry {
    /// The id as the stored list held it.
    pub instinct_id: Value,
    pub usage_count: f64,
    pub task_success_rate: f64,
}
