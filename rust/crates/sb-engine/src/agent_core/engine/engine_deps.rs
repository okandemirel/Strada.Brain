//! `engine/engine-deps.ts`: what one run carries, and what the engine is handed. The dependency
//! slice each module reads is a trait declared beside that module, mirroring the original's
//! `extends` chain.

use sb_turn::agents::orchestrator_intervention_pipeline::deps::UsageHandler;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_contracts::channels::channel_messages_interface::Attachment;
use sb_contracts::tasks::types::{GoalContext, TaskProgressUpdate};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_kernel::agent_core::control::iteration_health_core_adapter::IterationHealthCoreAdapter;
use sb_kernel::agents::iteration_health_tracker::IterationHealthTracker;
use sb_session::agents::memory_refresher::MemoryRefresher;
use sb_session::agents::orchestrator_session_manager::SessionRef;
use sb_session::agents::recall_ledger::RecallLedger;
use sb_turn::agents::orchestrator_intervention_pipeline::WorkerRunCollector;
pub use sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionMode;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRoutingContext,
};
use sb_verify::agents::autonomy::control_loop_tracker::ControlLoopTracker;
use sb_verify::agents::autonomy::error_recovery::ErrorRecoveryEngine;
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::strada_conformance::StradaConformanceGuard;
use sb_verify::agents::autonomy::task_planner::TaskPlanner;

/// `getSupervisorRoutingContext`, which more than one slice reads.
pub trait RoutingContextSource {
    fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext;
}

/// `emitProgress`.
pub type EmitProgress = Rc<dyn Fn(TaskProgressUpdate) -> Result<(), AppError>>;

/// `EngineRunContext`: the state of one run, shared as an `Rc` by the port's methods.
pub struct EngineRunContext {
    pub on_usage: Option<UsageHandler>,
    pub iteration_health: Rc<IterationHealthTracker>,
    pub health_adapter: Rc<IterationHealthCoreAdapter>,
    pub session: SessionRef,
    pub request_text: JsString,
    pub chat_id: String,
    pub metric_id: Option<String>,
    pub tool_exec_mode: ToolExecutionMode,
    pub workspace_lease: Option<Rc<dyn WorkspaceLease>>,
    pub workspace_lease_retained: Option<bool>,
    pub goal_context: Option<GoalContext>,
    pub real_tree_run: bool,
    pub execution_journal: Rc<RefCell<ExecutionJournal>>,
    pub self_verification: Rc<RefCell<SelfVerification>>,
    pub strada_conformance: Rc<StradaConformanceGuard>,
    pub error_recovery: Rc<ErrorRecoveryEngine>,
    pub task_planner: Rc<RefCell<TaskPlanner>>,
    pub control_loop_tracker: Option<Rc<RefCell<ControlLoopTracker>>>,
    pub system_prompt: RefCell<JsString>,
    pub goals_decomposed: Cell<bool>,
    pub restrict_to_progress_tools: Cell<bool>,
    pub identity_key: String,
    pub user_id: Option<String>,
    pub memory_owner_id: Option<String>,
    pub channel_type: Option<String>,
    pub attachments: Option<Vec<Attachment>>,
    pub conversation_scope: Option<String>,
    pub project_world_fingerprint: Option<String>,
    pub execution_strategy: RefCell<Option<SupervisorExecutionStrategy>>,
    pub last_assignment: RefCell<Option<SupervisorAssignment>>,
    pub last_tool_names: RefCell<Vec<String>>,
    pub last_provider_capabilities: RefCell<Option<ProviderCapabilities>>,
    /// Output tokens only: input re-counts the growing context on every call.
    pub cumulative_output_tokens: Cell<f64>,
    pub task_started_at_ms: f64,
    pub progress_language: ProgressLanguage,
    pub progress_title: JsString,
    pub emit_progress: EmitProgress,
    pub worker_collector: Option<Rc<RefCell<WorkerRunCollector>>>,
    pub profile_language: Option<String>,
    pub joins_parent_episode: bool,
    pub worker_monitor_scope: Option<String>,
    pub memory_refresher: Option<MemoryRefresher>,
    pub recall_ledger: RefCell<RecallLedger>,
    pub fixed_execution_strategy: Option<SupervisorExecutionStrategy>,
    pub plain_loop_step_index: Cell<f64>,
}
