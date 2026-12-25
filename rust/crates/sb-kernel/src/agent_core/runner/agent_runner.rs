//! The declarations of `agent-core/runner/agent-runner.ts` that the control plane needs: what a
//! run is asked and where its events go.

use std::any::Any;
use std::rc::Rc;

use sb_contracts::agent_core::control::budget::ChildBudget;
use sb_contracts::agent_core::control::run_clock::RunClockView;
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_contracts::agents::providers::provider_core_interface::UserContent;
use sb_contracts::agents::supervisor::supervisor_types::{WorkerRunMode, WorkerUsageEvent};
use sb_contracts::channels::channel_messages_interface::Attachment;
use sb_contracts::tasks::types::{
    GoalContext, SupervisorMode, TaskProgressUpdate, TaskWorkspacePolicy,
};
use sb_js::JsString;
use sb_rt::{AbortSignal, Thrown};

use crate::agent_core::engine::instinct_scope::InstinctOwner;

/// What `on_event` is declared to take; the control plane hands it the run's events as they are.
pub type AgentRunEvent = TaskProgressUpdate;

/// A non-empty chunk of the answer.
#[derive(Clone, Debug, PartialEq)]
pub struct VisibleChunk {
    pub text: JsString,
}

/// The four caller shapes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunnerMode {
    Interactive,
    Background,
    Worker,
    SupervisorNode,
}

impl RunnerMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Interactive => "interactive",
            Self::Background => "background",
            Self::Worker => "worker",
            Self::SupervisorNode => "supervisor-node",
        }
    }
}

/// The one axis on which interactive and background runs differ.
pub trait IOStrategy {
    fn mode(&self) -> RunnerMode;
    /// Every observable event: the heartbeat and narrative sink.
    fn on_event(&self, event: ProgressInput) -> Result<(), Thrown>;
    /// A sink for answer tokens, when the channel renders them.
    fn visible_sink(&self) -> Option<Rc<dyn Fn(VisibleChunk)>> {
        None
    }
    /// Delivers the terminal answer.
    fn deliver_final(&self, text: &JsString, state: &AgentState) -> Result<(), Thrown>;
    /// The control plane's cancel.
    fn external_signal(&self) -> AbortSignal;
}

/// Everything a run is asked, as data.
#[derive(Clone)]
pub struct AgentRunRequest {
    pub prompt: JsString,
    pub chat_id: String,
    pub channel_type: String,
    pub conversation_id: Option<String>,
    pub user_id: Option<String>,
    /// Whose user-scoped instincts the run retrieves when not `user_id`'s.
    pub instinct_owner: Option<InstinctOwner>,
    /// For metrics and the workspace.
    pub task_run_id: Option<String>,
    pub attachments: Option<Vec<Attachment>>,
    /// `None` is absent, `Some(None)` is `null`.
    pub user_content: Option<Option<UserContent>>,
    pub assigned_provider: Option<String>,
    pub assigned_model: Option<String>,
    /// The calling run's task-metric id.
    pub parent_metric_id: Option<String>,
    pub workspace_lease: Option<Rc<dyn WorkspaceLease>>,
    pub workspace_lease_retained: Option<bool>,
    /// "none": the run edits the real project root.
    pub workspace_policy: Option<TaskWorkspacePolicy>,
    pub supervisor_mode: Option<SupervisorMode>,
    pub goal_context: Option<GoalContext>,
    /// Whole-goal monitor scope; monitor events only.
    pub monitor_scope: Option<String>,
    pub worker_mode: Option<WorkerRunMode>,
    pub on_usage: Option<Rc<dyn Fn(WorkerUsageEvent)>>,
    /// The live session of an interactive run.
    pub interactive_session: Option<Rc<dyn Any>>,
    pub max_epochs: Option<f64>,
    pub parent_clock_view: Option<Rc<dyn RunClockView>>,
    pub child_budget: Option<ChildBudget>,
}
