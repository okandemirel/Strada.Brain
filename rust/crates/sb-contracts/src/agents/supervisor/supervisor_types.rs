//! `agents/supervisor/supervisor-types.ts`.

use sb_js::JsString;
use sb_js::number::number_to_string;

use crate::agents::providers::provider_core_interface::UserContent;
use crate::channels::channel_messages_interface::Attachment;
use sb_js::json::Value;

use crate::str_union::str_union;

pub use crate::agents::multi::workspace_lease_manager::WorkspaceLease;

#[derive(Clone, Debug, PartialEq)]
pub struct WorkerToolTrace {
    pub tool_name: String,
    /// The provider's own tool-call id, when the spine had one.
    pub tool_call_id: Option<Value>,
    pub success: bool,
    pub summary: JsString,
    pub timestamp: f64,
    pub workspace_id: Option<String>,
    /// The call's own arguments, capped and redacted.
    pub args: Option<JsString>,
}

/// A call that ran, as a turn reports it and the run keeps it until the result projection.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolTraceRow {
    pub tool_name: String,
    pub success: bool,
    pub args: Option<JsString>,
    pub tool_call_id: Value,
    pub result_text: Option<JsString>,
}

str_union!(VerificationStatus {
    Clean = "clean",
    Issues = "issues",
    NotApplicable = "not_applicable",
});

#[derive(Clone, Debug, PartialEq)]
pub struct WorkerVerificationResult {
    pub name: String,
    pub status: VerificationStatus,
    pub summary: JsString,
}

str_union!(ReviewSource {
    CodeReview = "code-review",
    Simplify = "simplify",
    SecurityReview = "security-review",
    Integration = "integration",
    CompletionReview = "completion-review",
});
str_union!(ReviewSeverity {
    Info = "info",
    Warning = "warning",
    Error = "error",
});

#[derive(Clone, Debug, PartialEq)]
pub struct WorkerReviewFinding {
    pub source: ReviewSource,
    pub severity: ReviewSeverity,
    pub message: JsString,
}

str_union!(ArtifactKind {
    Workspace = "workspace",
    Patch = "patch",
    Result = "result",
});

#[derive(Clone, Debug, PartialEq)]
pub struct WorkerArtifactMetadata {
    pub kind: ArtifactKind,
    pub summary: JsString,
    pub path: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkerUsageEvent {
    pub provider: String,
    /// The model that served the call, on the events of a run's own calls: the source casts its
    /// usage sink, and the consumers price by it.
    pub model: Option<String>,
    /// The full prompt, cached portion included.
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub cache_creation_input_tokens: Option<f64>,
    pub cache_read_input_tokens: Option<f64>,
}

/// The sink of a worker run's usage events. Its error reaches the call that reported.
pub type OnWorkerUsage =
    std::rc::Rc<dyn Fn(WorkerUsageEvent) -> Result<(), crate::error::AppError>>;

str_union!(NodeWorkspaces { PerNode = "per-node" });
str_union!(WorkspacePolicy { None = "none" });

#[derive(Clone, Default)]
pub struct WorkerExecutionEnvelope {
    pub chat_id: String,
    pub channel_type: Option<String>,
    pub conversation_id: Option<String>,
    pub user_id: Option<String>,
    pub task_run_id: Option<String>,
    pub assigned_provider: Option<String>,
    pub assigned_model: Option<String>,
    pub attachments: Option<Vec<Attachment>>,
    /// `undefined` and `null` are both absent.
    pub user_content: Option<UserContent>,
    pub on_usage: Option<OnWorkerUsage>,
    pub workspace_lease: Option<std::rc::Rc<dyn WorkspaceLease>>,
    /// "none": this run edits the real project root and must not be given a lease.
    pub workspace_policy: Option<WorkspacePolicy>,
    /// "per-node": every supervisor node gets a lease of its own.
    pub node_workspaces: Option<NodeWorkspaces>,
    /// Whole-goal monitor scope; monitor events only, never identity, session or memory.
    pub monitor_scope: Option<String>,
}

str_union!(WorkerRunMode {
    Interactive = "interactive",
    Background = "background",
    Delegated = "delegated",
});

#[derive(Clone)]
pub struct WorkerRunRequest {
    pub envelope: WorkerExecutionEnvelope,
    pub prompt: JsString,
    pub mode: WorkerRunMode,
}

str_union!(WorkerRunStatus {
    Completed = "completed",
    Failed = "failed",
    Blocked = "blocked",
});

#[derive(Clone, Debug, PartialEq)]
pub struct WorkerRunResult {
    pub status: WorkerRunStatus,
    pub final_summary: JsString,
    pub visible_response: JsString,
    pub provider: String,
    pub model: Option<String>,
    pub catalog_version: String,
    pub assignment_version: f64,
    pub workspace_id: Option<String>,
    pub touched_files: Vec<String>,
    pub tool_trace: Vec<WorkerToolTrace>,
    pub verification_results: Vec<WorkerVerificationResult>,
    pub review_findings: Vec<WorkerReviewFinding>,
    pub artifacts: Vec<WorkerArtifactMetadata>,
    pub reason: Option<JsString>,
}

/// The fields of the snapshot a catalog version is made of.
#[derive(Clone, Debug)]
pub struct CatalogSnapshotVersion<'a> {
    pub provider: &'a str,
    pub model: Option<&'a str>,
    pub updated_at: Option<f64>,
    pub stale: bool,
    pub degraded: bool,
}

pub fn create_catalog_version(snapshot: &CatalogSnapshotVersion<'_>) -> String {
    [
        snapshot.provider.to_owned(),
        snapshot.model.unwrap_or("default").to_owned(),
        snapshot
            .updated_at
            .map_or_else(|| "unknown".to_owned(), number_to_string),
        if snapshot.stale { "stale" } else { "fresh" }.to_owned(),
        if snapshot.degraded {
            "degraded"
        } else {
            "healthy"
        }
        .to_owned(),
    ]
    .join(":")
}
