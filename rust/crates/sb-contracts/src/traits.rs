//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[async_trait::async_trait(?Send)]
pub trait ParentRun {
    fn signal(&self) -> sb_rt::AbortSignal;
    fn budget(&self) -> std::rc::Rc<dyn crate::agent_core::control::budget::Budget>;
    fn clock_view(&self) -> std::rc::Rc<dyn crate::agent_core::control::run_clock::RunClockView>;
    fn metric_id(&self) -> Option<String>;
    fn instinct_user_id(&self) -> Option<String>;
}

#[async_trait::async_trait(?Send)]
pub trait NodeSupervisor {
    fn should_execute(
        &self,
        task: String,
        goal_tree: Option<crate::goals::types::GoalTree>,
    ) -> Result<bool, crate::AppError>;
    async fn execute(
        &self,
        task: String,
        context: crate::supervisor::supervisor_types::SupervisorContext,
    ) -> Result<Option<crate::supervisor::supervisor_types::SupervisorResult>, crate::AppError>;
}

#[async_trait::async_trait(?Send)]
pub trait CommandGate {
    async fn command_gate(
        &self,
        caller: crate::tasks::command_handler::ChatCaller,
        command: crate::tasks::types::TaskCommand,
        args: Vec<sb_js::JsString>,
    ) -> Result<bool, crate::AppError>;
    async fn handle(
        &self,
        chat_id: String,
        command: crate::tasks::types::TaskCommand,
        args: Vec<sb_js::JsString>,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> Result<(), crate::AppError>;
    /// `tryHandleImplicitRecovery`: true when the message was consumed. A provided method: a
    /// command handler over a real checkpoint store overrides it.
    async fn try_handle_implicit_recovery(
        &self,
        chat_id: String,
        text: sb_js::JsString,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> Result<bool, crate::AppError> {
        let _ = (chat_id, text, user_id, channel_type);
        Ok(false)
    }
    /// `handle` with a "command" that is no command name: `constructor` or `__proto__`, which
    /// the detector finds on the original's plain object. A command handler overrides it.
    async fn handle_object_member(
        &self,
        chat_id: String,
        member: &'static str,
        args: Vec<sb_js::JsString>,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> Result<(), crate::AppError> {
        let _ = (chat_id, member, args, user_id, channel_type);
        Ok(())
    }
}

#[async_trait::async_trait(?Send)]
pub trait TaskControl {
    fn submit(
        &self,
        chat_id: String,
        channel_type: String,
        prompt: String,
        options: Option<crate::traits::TaskControlSubmitOptions>,
    ) -> Result<crate::tasks::types::Task, crate::AppError>;
    /// `submit` with a prompt that may hold a lone surrogate, as a cut leaves it. An implementer
    /// that keeps JavaScript text overrides this; the others get it well-formed.
    fn submit_text(
        &self,
        chat_id: String,
        channel_type: String,
        prompt: sb_js::JsString,
        options: Option<crate::traits::TaskControlSubmitOptions>,
    ) -> Result<crate::tasks::types::Task, crate::AppError> {
        self.submit(chat_id, channel_type, prompt.to_string_lossy(), options)
    }
    fn get_status(
        &self,
        task_id: String,
    ) -> Result<Option<crate::tasks::types::Task>, crate::AppError>;
    fn list_active_tasks(
        &self,
        chat_id: String,
    ) -> Result<Vec<crate::tasks::types::Task>, crate::AppError>;
    fn list_all_active_tasks(&self) -> Result<Vec<crate::tasks::types::Task>, crate::AppError>;
    fn fail(&self, task_id: String, error: String) -> Result<(), crate::AppError>;
    /// `listTasks(chatId)`: the newest ten tasks of a chat. An implementer over a real manager
    /// overrides this.
    fn list_tasks(
        &self,
        chat_id: String,
    ) -> Result<Vec<crate::tasks::types::Task>, crate::AppError> {
        let _ = chat_id;
        Ok(Vec::new())
    }
    /// `countActiveForegroundTasks?.(excludedChatIds)`: `None` where the manager has no such
    /// method.
    fn count_active_foreground_tasks(
        &self,
        excluded_chat_ids: &[String],
    ) -> Option<Result<f64, crate::AppError>> {
        let _ = excluded_chat_ids;
        None
    }
    /// `hasActiveForegroundTasks?.()`: false where the manager has no such method.
    fn has_active_foreground_tasks(&self) -> Result<bool, crate::AppError> {
        Ok(false)
    }
    /// `cancel(taskId)`: an implementer over a real manager overrides this.
    fn cancel(&self, task_id: String) -> Result<(), crate::AppError> {
        let _ = task_id;
        Ok(())
    }
    /// `on?.(event, listener)` for the events that carry a task id. Nothing where the manager
    /// is not an emitter.
    fn on(&self, _event: &'static str, _listener: TaskListener) {}
    /// `off?.(event, listener)`: the listener is told by its `Rc`.
    fn off(&self, _event: &'static str, _listener: &TaskListener) {}
}

/// A listener of one task event; an `Err` is what it threw.
pub type TaskListener = std::rc::Rc<dyn Fn(&str) -> Result<(), crate::AppError>>;

/// What the heartbeat takes from `AgentCore` (`agent-core/agent-core.ts`).
pub trait AgentCoreLoop {
    /// `tick()`: the work before the first await is done by the call.
    fn tick(&self) -> crate::LocalFuture<'static, Result<(), crate::AppError>>;
    fn on_user_activity(&self, chat_id: Option<&str>);
}

#[async_trait::async_trait(?Send)]
pub trait MonitorSink {
    fn request_start(
        &self,
        conversation_scope: String,
        user_message: sb_js::JsString,
        monitor_scope: Option<String>,
    ) -> Result<(), crate::AppError>;
    fn join_episode(
        &self,
        conversation_scope: String,
        user_message: sb_js::JsString,
        monitor_scope: Option<String>,
    ) -> Result<(), crate::AppError>;
    fn goal_decomposed(
        &self,
        conversation_scope: String,
        goal_tree: crate::goals::types::GoalTree,
        monitor_scope: Option<String>,
    ) -> Result<(), crate::AppError>;
    fn goal_restructured(
        &self,
        conversation_scope: String,
        goal_tree: crate::goals::types::GoalTree,
        monitor_scope: Option<String>,
    ) -> Result<(), crate::AppError>;
    fn request_end(
        &self,
        conversation_scope: String,
        failed: Option<bool>,
        monitor_scope: Option<String>,
    ) -> Result<(), crate::AppError>;
    fn join_episode_end(
        &self,
        conversation_scope: String,
        failed: Option<bool>,
        monitor_scope: Option<String>,
    ) -> Result<(), crate::AppError>;
    fn step_batch(
        &self,
        conversation_scope: String,
        batch_index: f64,
        tool_label: String,
        monitor_scope: Option<String>,
        prior_batch_failed: Option<bool>,
    ) -> Result<(), crate::AppError>;
}

#[async_trait::async_trait(?Send)]
pub trait SpendLedger {
    fn insert_budget_entry(
        &self,
        entry: crate::traits::SpendLedgerInsertBudgetEntryEntry,
    ) -> Result<(), crate::AppError>;
    fn sum_budget_since(&self, since_ms: f64) -> Result<f64, crate::AppError>;
    fn sum_budget_for_source(
        &self,
        source: String,
        window_start: f64,
    ) -> Result<f64, crate::AppError>;
    fn set_daemon_state(&self, key: String, value: String) -> Result<(), crate::AppError>;
    fn get_daemon_state(&self, key: String) -> Result<Option<String>, crate::AppError>;
}

#[async_trait::async_trait(?Send)]
pub trait VaultDirectory {
    fn get_init_state(
        &self,
        id: String,
    ) -> Result<Option<crate::vault::vault_registry::VaultInitState>, crate::AppError>;
    fn resolve(
        &self,
        requested: String,
    ) -> Result<Option<std::rc::Rc<dyn crate::vault::vault_interface::IVault>>, crate::AppError>;
    fn ids(&self) -> Result<Vec<String>, crate::AppError>;
    fn list(
        &self,
    ) -> Result<Vec<std::rc::Rc<dyn crate::vault::vault_interface::IVault>>, crate::AppError>;
    fn resolve_vault_for_path(
        &self,
        abs_or_rel_path: String,
        cwd: Option<String>,
    ) -> Result<Option<std::rc::Rc<dyn crate::vault::vault_interface::IVault>>, crate::AppError>;
}

#[async_trait::async_trait(?Send)]
pub trait TrajectoryStore {
    fn get_latest_trajectory_verdict_scores(
        &self,
        trajectory_ids: Vec<String>,
    ) -> Result<
        Vec<(
            String,
            crate::traits::TrajectoryStoreGetLatestTrajectoryVerdictScoresResultItem1,
        )>,
        crate::AppError,
    >;
    fn get_trajectories(
        &self,
        options: crate::traits::TrajectoryStoreGetTrajectoriesOptions,
    ) -> Result<Vec<crate::learning::types::Trajectory>, crate::AppError>;
}

#[async_trait::async_trait(?Send)]
pub trait LearningSink {
    async fn observe_correction(
        &self,
        params: crate::traits::LearningSinkObserveCorrectionParams,
    ) -> Result<(), crate::AppError>;
    fn record_trajectory(
        &self,
        params: crate::traits::LearningSinkRecordTrajectoryParams,
    ) -> Result<(), crate::AppError>;
}

#[async_trait::async_trait(?Send)]
pub trait ErrorLessons {
    fn enable(&self) -> Result<(), crate::AppError>;
    fn disable(&self) -> Result<(), crate::AppError>;
    fn on_before_error_analysis(
        &self,
        context: crate::learning::hooks::error_learning_hooks::ErrorContext,
    ) -> Result<crate::traits::ErrorLessonsOnBeforeErrorAnalysisResult, crate::AppError>;
    async fn on_after_error_resolution(
        &self,
        resolution: crate::learning::hooks::error_learning_hooks::ResolutionContext,
    ) -> Result<(), crate::AppError>;
    fn discard_exposure(&self, correlation_id: String) -> Result<(), crate::AppError>;
}

#[async_trait::async_trait(?Send)]
pub trait ToolCatalog {
    fn register_or_update(
        &self,
        tool: std::rc::Rc<dyn crate::agents::tools::tool_interface::ITool>,
        metadata: Option<crate::traits::ToolCatalogRegisterOrUpdateMetadata>,
    ) -> Result<(), crate::AppError>;
    fn unregister(&self, name: String) -> Result<bool, crate::AppError>;
    fn get(
        &self,
        name: String,
    ) -> Result<Option<std::rc::Rc<dyn crate::agents::tools::tool_interface::ITool>>, crate::AppError>;
    fn has(&self, name: String) -> Result<bool, crate::AppError>;
    fn get_metadata(
        &self,
        name: String,
    ) -> Result<Option<crate::core::tool_registry_types::ToolMetadata>, crate::AppError>;
    async fn execute(
        &self,
        name: String,
        input: sb_js::json::Object,
        context: crate::agents::tools::tool_core_interface::ToolContext,
    ) -> Result<crate::agents::tools::tool_core_interface::ToolExecutionResult, crate::AppError>;
}

#[async_trait::async_trait(?Send)]
pub trait CampaignControl {
    fn follow_requester(
        &self,
        msg: crate::channels::channel_messages_interface::IncomingMessage,
    ) -> Result<(), crate::AppError>;
    async fn try_handle_incoming(
        &self,
        msg: crate::channels::channel_messages_interface::IncomingMessage,
    ) -> Result<bool, crate::AppError>;
}

#[async_trait::async_trait(?Send)]
pub trait UpdateControl {
    async fn request_immediate_check(
        &self,
    ) -> Result<crate::core::auto_updater::UpdateCheckResult, crate::AppError>;
}

#[derive(Clone)]
pub struct TaskControlSubmitOptions {
    pub origin: Option<crate::daemon::daemon_types::TaskOrigin>,
    pub trigger_name: Option<String>,
    pub workspace_policy: Option<String>,
    pub supervisor_mode: Option<crate::traits::TaskControlSubmitOptionsSupervisorMode>,
    pub goal_tree: Option<crate::goals::types::GoalTree>,
    pub force_shared_planning: Option<bool>,
    pub user_content: Option<crate::traits::TaskControlSubmitOptionsUserContent>,
    pub attachments: Option<Vec<crate::channels::channel_messages_interface::Attachment>>,
    pub orchestrator: Option<std::rc::Rc<dyn crate::tasks::orchestrator_contract::IOrchestrator>>,
    pub conversation_id: Option<String>,
    pub user_id: Option<String>,
    pub parent_id: Option<String>,
    pub goal_root_id: Option<String>,
    pub agent_id: Option<String>,
    pub campaign_id: Option<String>,
}

#[derive(Clone)]
pub enum TaskControlSubmitOptionsSupervisorMode {
    Auto,
    Off,
}

#[derive(Clone)]
pub enum TaskControlSubmitOptionsUserContent {
    V0(Box<String>),
    Array(Box<Vec<crate::agents::providers::provider_core_interface::MessageContent>>),
}

#[derive(Clone)]
pub struct SpendLedgerInsertBudgetEntryEntry {
    pub model: Option<String>,
    pub cost_usd: f64,
    pub tokens_in: Option<f64>,
    pub tokens_out: Option<f64>,
    pub trigger_name: Option<String>,
    pub timestamp: f64,
}

#[derive(Clone)]
pub struct TrajectoryStoreGetLatestTrajectoryVerdictScoresResultItem1 {
    pub score: f64,
    pub created_at: f64,
}

#[derive(Clone)]
pub struct TrajectoryStoreGetTrajectoriesOptions {
    pub since: Option<f64>,
    pub limit: Option<f64>,
}

#[derive(Clone)]
pub struct LearningSinkObserveCorrectionParams {
    pub session_id: String,
    pub tool_name: String,
    pub original_input: sb_js::json::Object,
    pub original_output: String,
    pub corrected_output: String,
    pub correction: String,
}

#[derive(Clone)]
pub struct LearningSinkRecordTrajectoryParams {
    pub session_id: String,
    pub chat_id: Option<String>,
    pub task_run_id: Option<String>,
    pub user_id: Option<String>,
    pub project_id: Option<String>,
    pub task_description: String,
    pub steps: Vec<crate::learning::types::TrajectoryStep>,
    pub outcome: crate::learning::types::TrajectoryOutcome,
    pub applied_instinct_ids: Option<Vec<String>>,
}

#[derive(Clone)]
pub struct ErrorLessonsOnBeforeErrorAnalysisResult {
    pub suggestions: Vec<crate::learning::types::PatternMatch>,
    pub recovery_injection: String,
    pub correlation_id: String,
}

#[derive(Clone)]
pub struct ToolCatalogRegisterOrUpdateMetadata {
    pub name: Option<String>,
    pub description: Option<String>,
    pub category: Option<crate::core::tool_registry_types::ToolCategory>,
    pub dangerous: Option<bool>,
    pub requires_confirmation: Option<bool>,
    pub read_only: Option<bool>,
    pub read_only_inferred: Option<bool>,
    pub dependencies: Option<Vec<String>>,
    pub control_plane_only: Option<bool>,
    pub requires_bridge: Option<bool>,
    pub installed: Option<bool>,
    pub available: Option<bool>,
    pub availability_reason: Option<String>,
}
