//! What a run's prologue is asked for and hands back.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::LocalFuture;
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_contracts::agents::providers::provider_core_interface::UserContent;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::supervisor::supervisor_types::WorkerUsageEvent;
use sb_contracts::channels::channel_messages_interface::Attachment;
use sb_contracts::tasks::types::{GoalContext, TaskWorkspacePolicy};
use sb_js::JsString;
use sb_kernel::agent_core::control::policy::PolicySeed;
use sb_kernel::agent_core::engine::instinct_scope::InstinctOwner;
use sb_kernel::agent_core::runner::agent_runner::RunnerMode;
use sb_kernel::agents::iteration_health_tracker::IterationHealthTracker;
use sb_session::agents::memory_refresher::MemoryRefresher;
use sb_session::agents::orchestrator_session_manager::SessionRef;
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;

use crate::agent_core::runner::agent_runner::AgentRunResult;

/// The run request as the port's setup reads it.
#[derive(Clone)]
pub struct AgentRunSetupInput {
    pub prompt: JsString,
    pub chat_id: String,
    pub channel_type: String,
    /// With `conversation_id`, what the identity key is made of.
    pub user_id: Option<String>,
    /// Whose user-scoped instincts setup retrieves when not `user_id`'s.
    pub instinct_owner: Option<InstinctOwner>,
    pub conversation_id: Option<String>,
    pub attachments: Option<Vec<Attachment>>,
    /// `None` is absent, `Some(None)` is `null`.
    pub user_content: Option<Option<UserContent>>,
    pub mode: RunnerMode,
    pub assigned_provider: Option<String>,
    pub assigned_model: Option<String>,
    pub task_run_id: Option<String>,
    pub parent_metric_id: Option<String>,
    pub on_usage: Option<Rc<dyn Fn(WorkerUsageEvent)>>,
    pub workspace_lease: Option<Rc<dyn WorkspaceLease>>,
    pub workspace_lease_retained: Option<bool>,
    /// "none": a repair of the real tree, with no lease.
    pub workspace_policy: Option<TaskWorkspacePolicy>,
    pub goal_context: Option<GoalContext>,
    /// Monitor events only; identity and session are unchanged.
    pub monitor_scope: Option<String>,
}

/// The per-run context the spine carries.
#[derive(Clone)]
pub struct RunSetup {
    pub system_prompt: JsString,
    pub session: SessionRef,
    pub execution_journal: Rc<RefCell<ExecutionJournal>>,
    pub memory_refresher: Option<MemoryRefresher>,
    pub identity_key: String,
    pub fallback_provider: Rc<dyn IAIProvider>,
    /// The live tracker behind the failure ledger's health core.
    pub iteration_health: Rc<IterationHealthTracker>,
    pub metric_id: String,
    pub enable_goal_detection: bool,
    /// Insights retrieved in the prologue, seeded into the first state.
    pub learned_insights: Option<Vec<JsString>>,
    /// Whose user-scoped instincts setup retrieved; lent to the run's sub-agents.
    pub instinct_user_id: Option<String>,
}

pub trait SetupPort {
    /// Assembles the whole per-run context.
    fn setup_run(
        &self,
        request: AgentRunSetupInput,
    ) -> LocalFuture<'static, Result<RunSetup, AppError>>;

    /// Runs the whole run inside the task-execution scope. An implementation hands `run` on
    /// (inside its scope) and adds no await to it.
    fn with_run_task_context(
        &self,
        input: AgentRunSetupInput,
        run: LocalFuture<'static, Result<AgentRunResult, AppError>>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>>;

    /// The config defaults the run's budget policy is resolved from.
    fn build_policy_seed(&self) -> Result<PolicySeed, AppError>;
}
