//! `tasks/types.ts`.

use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::{Value, stringify};
use sb_rt::AbortSignal;

use crate::agents::providers::provider_core_interface::UserContent;
use crate::agents::supervisor::supervisor_types::WorkspaceLease;
use crate::channels::channel_messages_interface::Attachment;
use crate::daemon::daemon_types::TaskOrigin;
use crate::goals::types::GoalTree;
use crate::str_union::str_union;
use crate::tasks::orchestrator_contract::{IOrchestrator, ProgressSink};
use crate::tasks::test_verdict::TaskTestVerdict;

/// Branded in the source; a brand has no run-time value.
pub type TaskId = String;

/// `task_` and eight hex digits.
pub fn generate_task_id() -> Result<TaskId, getrandom::Error> {
    let mut b = [0_u8; 4];
    getrandom::fill(&mut b)?;
    Ok(format!("task_{:08x}", u32::from_be_bytes(b)))
}

pub fn get_task_conversation_key(
    chat_id: &str,
    channel_type: &str,
    conversation_id: Option<&str>,
) -> String {
    let conversation = conversation_id
        .map(sb_js::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(chat_id);
    let pair = Value::Array(vec![
        Value::String(channel_type.into()),
        Value::String(conversation.into()),
    ]);
    // Two strings in an array cannot be too deep to write.
    stringify(&pair).unwrap_or_default()
}

/// The channel of the daemon's own runs.
pub const DAEMON_RUN_CHANNEL: &str = "daemon";
/// The channel `/goal` submits its background goal on.
pub const GOAL_RUN_CHANNEL: &str = "goal";
/// The channels of a run no chat channel delivered; in the source's set order.
pub const SYSTEM_RUN_CHANNELS: [&str; 2] = [DAEMON_RUN_CHANNEL, GOAL_RUN_CHANNEL];

str_union!(TaskStatus {
    Pending = "pending",
    Planning = "planning",
    Executing = "executing",
    Completed = "completed",
    Failed = "failed",
    Blocked = "blocked",
    Cancelled = "cancelled",
    Paused = "paused",
    WaitingForInput = "waiting_for_input",
});

/// States of a task that is still alive; in the source's set order.
pub const ACTIVE_STATUSES: [TaskStatus; 5] = [
    TaskStatus::Pending,
    TaskStatus::Planning,
    TaskStatus::Executing,
    TaskStatus::Paused,
    TaskStatus::WaitingForInput,
];

/// Terminal states; in the source's set order.
pub const TERMINAL_STATUSES: [TaskStatus; 4] = [
    TaskStatus::Completed,
    TaskStatus::Failed,
    TaskStatus::Blocked,
    TaskStatus::Cancelled,
];

str_union!(TaskProgressKind {
    Other = "other",
    Status = "status",
    /// Liveness only: re-arms the inactivity watchdog without emitting UI.
    Heartbeat = "heartbeat",
    Editing = "editing",
    Verification = "verification",
    Analysis = "analysis",
    Inspection = "inspection",
    Clarification = "clarification",
    Visibility = "visibility",
    Replanning = "replanning",
    Delegation = "delegation",
    LoopRecovery = "loop_recovery",
    Goal = "goal",
});

#[derive(Clone, Debug, PartialEq)]
pub struct TaskProgressSignal {
    pub kind: TaskProgressKind,
    pub message: JsString,
    pub user_summary: Option<JsString>,
    pub reason: Option<JsString>,
    pub files: Option<Vec<String>>,
    pub tool_names: Option<Vec<String>>,
    pub delegation_type: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TaskProgressUpdate {
    Text(JsString),
    Signal(TaskProgressSignal),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProgressEntry {
    pub timestamp: f64,
    pub message: JsString,
}

str_union!(TaskCancelReason {
    Superseded = "superseded",
    User = "user",
});
str_union!(TaskWorkspacePolicy { None = "none" });
str_union!(SupervisorMode {
    Auto = "auto",
    Off = "off",
});

#[derive(Clone)]
pub struct Task {
    pub id: TaskId,
    pub chat_id: String,
    pub channel_type: String,
    pub conversation_id: Option<String>,
    /// Whole-goal monitor scope; monitor events only.
    pub monitor_scope: Option<String>,
    pub user_id: Option<String>,
    pub goal_root_id: Option<String>,
    /// The multi-agent instance this task runs for.
    pub agent_id: Option<String>,
    /// The campaign this task serves.
    pub campaign_id: Option<String>,
    pub title: JsString,
    pub status: TaskStatus,
    pub prompt: JsString,
    pub result: Option<JsString>,
    /// Test verdict derived from tool evidence at settle.
    pub verification: Option<TaskTestVerdict>,
    pub error: Option<JsString>,
    pub progress: Vec<ProgressEntry>,
    pub created_at: f64,
    pub updated_at: f64,
    /// "user": a person stopped this work. "superseded": the campaign resubmits it.
    pub cancel_reason: Option<TaskCancelReason>,
    pub completed_at: Option<f64>,
    pub parent_id: Option<TaskId>,
    pub origin: Option<TaskOrigin>,
    pub trigger_name: Option<String>,
    /// "none": run against the real project root.
    pub workspace_policy: Option<TaskWorkspacePolicy>,
    /// "off": one agent, no supervisor plan, no task lease.
    pub supervisor_mode: Option<SupervisorMode>,
    pub goal_tree: Option<GoalTree>,
    pub force_shared_planning: Option<bool>,
    pub user_content: Option<UserContent>,
    pub attachments: Option<Vec<Attachment>>,
    pub orchestrator: Option<Rc<dyn IOrchestrator>>,
    /// What a run of this task reserves, when it says so. No product code sets it.
    pub estimated_cost_usd: Option<f64>,
}

str_union!(TaskCommand {
    Status = "status",
    Cancel = "cancel",
    Tasks = "tasks",
    Detail = "detail",
    Help = "help",
    Pause = "pause",
    Resume = "resume",
    Model = "model",
    Goal = "goal",
    Autonomous = "autonomous",
    Persona = "persona",
    Daemon = "daemon",
    Agent = "agent",
    Routing = "routing",
    Token = "token",
    Retry = "retry",
    Continue = "continue",
    Vault = "vault",
    Run = "run",
    Campaign = "campaign",
    Measure = "measure",
    Guardian = "guardian",
});

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedCommand {
    pub command: TaskCommand,
    /// The words after the command, lone surrogates and all.
    pub args: Vec<JsString>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskRequest {
    pub prompt: JsString,
}

/// The source's `type` tag is the variant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClassificationResult {
    Command(ParsedCommand),
    TaskRequest(TaskRequest),
}

/// Goal tree context for substep emission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoalContext {
    pub root_id: String,
    pub node_id: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TaskUsageEvent {
    pub provider: String,
    /// The model that served the turn, when the routing layer knows it.
    pub model: Option<String>,
    pub input_tokens: f64,
    pub output_tokens: f64,
    /// Cached share of the prompt, a subset of `input_tokens`.
    pub cache_creation_input_tokens: Option<f64>,
    pub cache_read_input_tokens: Option<f64>,
}

#[derive(Clone)]
pub struct BackgroundTaskOptions {
    pub signal: AbortSignal,
    pub on_progress: ProgressSink,
    pub chat_id: String,
    pub channel_type: String,
    pub task_run_id: Option<String>,
    pub conversation_id: Option<String>,
    pub user_id: Option<String>,
    /// Fixed provider assignment for delegated supervisor child runs.
    pub assigned_provider: Option<String>,
    pub assigned_model: Option<String>,
    pub attachments: Option<Vec<Attachment>>,
    pub user_content: Option<UserContent>,
    pub parent_metric_id: Option<String>,
    pub on_usage: Option<Rc<dyn Fn(TaskUsageEvent) -> Result<(), crate::error::AppError>>>,
    pub workspace_lease: Option<Rc<dyn WorkspaceLease>>,
    pub supervisor_mode: Option<SupervisorMode>,
    pub goal_context: Option<GoalContext>,
    /// Whole-goal monitor scope; monitor events only.
    pub monitor_scope: Option<String>,
}
