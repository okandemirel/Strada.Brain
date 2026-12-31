//! The result and context declarations of `supervisor/supervisor-types.ts`.

use std::rc::Rc;

use sb_js::JsString;
use sb_rt::AbortSignal;
use sb_values::agents::autonomy::terminal_key::TerminalKey;

use crate::agent_core::control::budget::{Budget, ChildBudget};
use crate::agents::providers::billed_call::ServedUsageSink;
use crate::agents::providers::provider_core_interface::ToolResult;
use crate::agents::supervisor::supervisor_types::WorkerExecutionEnvelope;
use crate::goals::types::GoalTree;
use crate::str_union::str_union;
use crate::{AppError, LocalFuture};

str_union!(NodeStatus {
    Ok = "ok",
    Failed = "failed",
    Skipped = "skipped",
    Cancelled = "cancelled",
});

str_union!(FileChangeAction {
    Create = "create",
    Modify = "modify",
    Delete = "delete",
});

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub action: FileChangeAction,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NodeResult {
    pub node_id: String,
    pub status: NodeStatus,
    pub output: JsString,
    pub blocked_reason: Option<JsString>,
    pub artifacts: Vec<FileChange>,
    pub tool_results: Vec<ToolResult>,
    pub provider: String,
    pub model: String,
    pub cost: f64,
    pub duration: f64,
    pub terminal_key: Option<TerminalKey>,
    /// `Some` is the source's `true`.
    pub infrastructure_fault: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VerificationReport {
    pub candidates: f64,
    pub verified: f64,
    pub approved: f64,
    pub flagged: f64,
    pub rejected: f64,
    pub not_verified: f64,
    pub same_provider: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorResult {
    pub success: bool,
    pub output: JsString,
    pub total_nodes: f64,
    pub succeeded: f64,
    pub failed: f64,
    pub blocked: f64,
    pub skipped: f64,
    pub total_cost: f64,
    pub total_duration: f64,
    pub node_results: Vec<NodeResult>,
    pub partial: bool,
    pub verification: Option<VerificationReport>,
}

/// `onGoalDecomposed`: what it throws stops the run that decomposed.
pub type OnGoalDecomposed = Rc<dyn Fn(GoalTree) -> Result<(), AppError>>;

pub type ReportUpdate = Rc<dyn Fn(JsString) -> Option<LocalFuture<'static, Result<(), AppError>>>>;

/// The execution envelope, with what a supervisor run adds (its `userContent` is the
/// envelope's).
#[derive(Clone, Default)]
pub struct SupervisorContext {
    pub envelope: WorkerExecutionEnvelope,
    pub signal: Option<AbortSignal>,
    pub planning_prompt: Option<JsString>,
    pub goal_tree: Option<GoalTree>,
    pub on_goal_decomposed: Option<OnGoalDecomposed>,
    pub on_planning_usage: Option<ServedUsageSink>,
    pub report_update: Option<ReportUpdate>,
    pub on_liveness: Option<Rc<dyn Fn()>>,
    pub run_budget: Option<Rc<dyn Budget>>,
    pub node_budget: Option<ChildBudget>,
}
