//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub enum TaskCommand {
    Status,
    Cancel,
    Tasks,
    Detail,
    Help,
    Pause,
    Resume,
    Model,
    Goal,
    Autonomous,
    Persona,
    Daemon,
    Agent,
    Routing,
    Token,
    Retry,
    Continue,
    Vault,
    Run,
    Campaign,
    Measure,
    Guardian,
}

#[derive(Clone)]
pub enum TaskCancelReason {
    User,
    Superseded,
}

#[derive(Clone)]
pub enum TaskSupervisorMode {
    Auto,
    Off,
}

#[derive(Clone)]
pub enum TaskUserContent {
    V0(Box<String>),
    Array(Box<Vec<crate::agents_providers_provider_core_interface::MessageContent>>),
}

#[derive(Clone)]
pub struct Task {
    pub id: String,
    pub chat_id: String,
    pub channel_type: String,
    pub conversation_id: Option<String>,
    pub monitor_scope: Option<String>,
    pub user_id: Option<String>,
    pub goal_root_id: Option<String>,
    pub agent_id: Option<String>,
    pub campaign_id: Option<String>,
    pub title: String,
    pub status: crate::tasks_types::TaskStatus,
    pub prompt: String,
    pub result: Option<String>,
    pub verification: Option<crate::tasks_test_verdict::TaskTestVerdict>,
    pub error: Option<String>,
    pub progress: Vec<crate::tasks_types::ProgressEntry>,
    pub created_at: f64,
    pub updated_at: f64,
    pub cancel_reason: Option<crate::tasks_types::TaskCancelReason>,
    pub completed_at: Option<f64>,
    pub parent_id: Option<String>,
    pub origin: Option<crate::daemon_daemon_types::TaskOrigin>,
    pub trigger_name: Option<String>,
    pub workspace_policy: Option<String>,
    pub supervisor_mode: Option<crate::tasks_types::TaskSupervisorMode>,
    pub goal_tree: Option<crate::goals_types::GoalTree>,
    pub force_shared_planning: Option<bool>,
    pub user_content: Option<crate::tasks_types::TaskUserContent>,
    pub attachments: Option<Vec<crate::channels_channel_messages_interface::Attachment>>,
    pub orchestrator: Option<std::rc::Rc<dyn crate::tasks_orchestrator_contract::IOrchestrator>>,
}

#[derive(Clone)]
pub enum TaskStatus {
    Pending,
    Planning,
    Executing,
    Completed,
    Failed,
    Blocked,
    Cancelled,
    Paused,
    WaitingForInput,
}

#[derive(Clone)]
pub struct ProgressEntry {
    pub timestamp: f64,
    pub message: String,
}
