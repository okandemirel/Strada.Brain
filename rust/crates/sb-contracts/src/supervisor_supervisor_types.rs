//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub enum SupervisorContextUserContent {
    V0(Box<String>),
    Array(Box<Vec<crate::agents_providers_provider_core_interface::MessageContent>>),
}

#[derive(Clone)]
pub struct SupervisorContext {
    pub signal: Option<sb_rt::AbortSignal>,
    pub user_content: Option<crate::supervisor_supervisor_types::SupervisorContextUserContent>,
    pub planning_prompt: Option<String>,
    pub goal_tree: Option<crate::goals_types::GoalTree>,
    pub on_goal_decomposed: Option<std::rc::Rc<dyn Fn(crate::goals_types::GoalTree)>>,
    pub on_planning_usage: Option<crate::agents_providers_billed_call::ServedUsageSink>,
    pub report_update: Option<std::rc::Rc<dyn Fn(String) -> Option<()>>>,
    pub on_liveness: Option<std::rc::Rc<dyn Fn()>>,
    pub run_budget: Option<std::rc::Rc<dyn crate::agent_core_control_budget::Budget>>,
    pub node_budget: Option<crate::agent_core_control_budget::ChildBudget>,
    pub chat_id: String,
    pub channel_type: Option<String>,
    pub conversation_id: Option<String>,
    pub user_id: Option<String>,
    pub task_run_id: Option<String>,
    pub assigned_provider: Option<String>,
    pub assigned_model: Option<String>,
    pub attachments: Option<Vec<crate::channels_channel_messages_interface::Attachment>>,
    pub on_usage:
        Option<std::rc::Rc<dyn Fn(crate::agents_supervisor_supervisor_types::WorkerUsageEvent)>>,
    pub workspace_lease:
        Option<std::rc::Rc<dyn crate::agents_multi_workspace_lease_manager::WorkspaceLease>>,
    pub workspace_policy: Option<String>,
    pub node_workspaces: Option<String>,
    pub monitor_scope: Option<String>,
}

#[derive(Clone)]
pub struct SupervisorResult {
    pub success: bool,
    pub output: String,
    pub total_nodes: f64,
    pub succeeded: f64,
    pub failed: f64,
    pub blocked: f64,
    pub skipped: f64,
    pub total_cost: f64,
    pub total_duration: f64,
    pub node_results: Vec<crate::supervisor_supervisor_types::NodeResult>,
    pub partial: bool,
    pub verification: Option<crate::supervisor_supervisor_types::VerificationReport>,
}

#[derive(Clone)]
pub enum NodeResultStatus {
    Failed,
    Ok,
    Skipped,
    Cancelled,
}

#[derive(Clone)]
pub struct NodeResult {
    pub node_id: String,
    pub status: crate::supervisor_supervisor_types::NodeResultStatus,
    pub output: String,
    pub blocked_reason: Option<String>,
    pub artifacts: Vec<crate::supervisor_supervisor_types::FileChange>,
    pub tool_results: Vec<crate::agents_providers_provider_core_interface::ToolResult>,
    pub provider: String,
    pub model: String,
    pub cost: f64,
    pub duration: f64,
    pub terminal_key: Option<crate::agents_autonomy_terminal_key::TerminalKey>,
    pub infrastructure_fault: Option<bool>,
}

#[derive(Clone)]
pub struct VerificationReport {
    pub candidates: f64,
    pub verified: f64,
    pub approved: f64,
    pub flagged: f64,
    pub rejected: f64,
    pub not_verified: f64,
    pub same_provider: Option<f64>,
}

#[derive(Clone)]
pub enum FileChangeAction {
    Create,
    Modify,
    Delete,
}

#[derive(Clone)]
pub struct FileChange {
    pub path: String,
    pub action: crate::supervisor_supervisor_types::FileChangeAction,
}
