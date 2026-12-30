//! The types the parts share, and the seam `new Orchestrator(..)` is made through.

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::{
    FrameworkKnowledge, Orchestrator, OrchestratorOptions, WorkerToolMetadata,
};
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::memory::unified::unified_memory_interface::MemoryEmbeddingConfig;
use sb_contracts::traits::{CommandGate, MonitorSink};
use sb_contracts::{AppError, LocalFuture};
use sb_goals::goals::goal_storage::GoalStorage;
use sb_records::checkpoint_store::TaskCheckpointStore;
use sb_rt::Task;

/// The errors this file raises itself.
#[derive(Debug, thiserror::Error)]
pub enum AgentManagerError {
    #[error(
        "Agent {0} has an active task; cancel it (or stop without force) before a forced stop."
    )]
    ActiveTask(String),
    #[error("Invalid agent ID format: {0}")]
    InvalidAgentId(String),
}

impl From<AgentManagerError> for AppError {
    fn from(error: AgentManagerError) -> Self {
        AppError::new(error.to_string())
    }
}

/// Configuration for per-agent memory creation.
#[derive(Clone)]
pub struct MemoryConfig {
    pub dimensions: f64,
    pub db_base_path: String,
    /// The root memory's embedder; without it agent memories hold hash-fallback vectors.
    pub embedding: Option<MemoryEmbeddingConfig>,
}

/// The tool registry, as far as this file uses it.
pub trait ToolRegistryLike {
    fn get_all_tools(&self) -> Vec<Rc<dyn ITool>>;
    /// The registry's own map, read live: availability changes during a run.
    fn get_metadata_map(&self) -> Rc<RefCell<LinkedHashMap<String, WorkerToolMetadata>>>;
}

/// `(parentAgentId, depth) => ITool[]`.
pub type DelegationToolFactory = Rc<dyn Fn(&str, f64) -> Result<Vec<Rc<dyn ITool>>, AppError>>;

/// What the manager uses of an agent's orchestrator.
pub trait AgentOrchestrator {
    fn set_unified_budget_manager(&self, manager: Rc<UnifiedBudgetManager>);
    fn set_workspace_bus(&self, bus: WorkspaceBus);
    fn set_monitor_lifecycle(&self, lifecycle: Rc<dyn MonitorSink>);
    fn set_goal_storage(&self, storage: Rc<GoalStorage>);
    fn set_task_checkpoint_store(&self, store: Rc<TaskCheckpointStore>);
    fn set_command_gate(&self, gate: Option<Rc<dyn CommandGate>>);
    fn set_framework_prompt_generator(
        &self,
        generator: Rc<dyn FrameworkKnowledge>,
    ) -> Result<(), AppError>;
    fn add_tool(&self, tool: Rc<dyn ITool>) -> Result<(), AppError>;
    fn handle_message(&self, msg: IncomingMessage) -> LocalFuture<'static, Result<(), AppError>>;
    fn cleanup_sessions(&self) -> Result<(), AppError>;
    fn dispose(&self) -> Task<()>;
    /// The orchestrator itself, for who runs work on it; `None` only for a stand-in.
    fn engine(&self) -> Option<Rc<Orchestrator>>;
}

impl AgentOrchestrator for Rc<Orchestrator> {
    fn set_unified_budget_manager(&self, manager: Rc<UnifiedBudgetManager>) {
        Orchestrator::set_unified_budget_manager(self, manager);
    }
    fn set_workspace_bus(&self, bus: WorkspaceBus) {
        Orchestrator::set_workspace_bus(self, bus);
    }
    fn set_monitor_lifecycle(&self, lifecycle: Rc<dyn MonitorSink>) {
        Orchestrator::set_monitor_lifecycle(self, lifecycle);
    }
    fn set_goal_storage(&self, storage: Rc<GoalStorage>) {
        Orchestrator::set_goal_storage(self, storage);
    }
    fn set_task_checkpoint_store(&self, store: Rc<TaskCheckpointStore>) {
        Orchestrator::set_task_checkpoint_store(self, store);
    }
    fn set_command_gate(&self, gate: Option<Rc<dyn CommandGate>>) {
        Orchestrator::set_command_gate(self, gate);
    }
    fn set_framework_prompt_generator(
        &self,
        generator: Rc<dyn FrameworkKnowledge>,
    ) -> Result<(), AppError> {
        Orchestrator::set_framework_prompt_generator(self, generator)
            .map_err(|e| e.into_app_error())
    }
    fn add_tool(&self, tool: Rc<dyn ITool>) -> Result<(), AppError> {
        Orchestrator::add_tool(self, tool, None).map_err(|e| e.into_app_error())
    }
    fn handle_message(&self, msg: IncomingMessage) -> LocalFuture<'static, Result<(), AppError>> {
        Orchestrator::handle_message(self, msg)
    }
    fn cleanup_sessions(&self) -> Result<(), AppError> {
        Orchestrator::cleanup_sessions(self, None)
    }
    fn dispose(&self) -> Task<()> {
        Orchestrator::dispose(self)
    }
    fn engine(&self) -> Option<Rc<Orchestrator>> {
        Some(self.clone())
    }
}

/// `new Orchestrator(..)`.
pub type AgentOrchestratorFactory =
    Rc<dyn Fn(OrchestratorOptions) -> Result<Rc<dyn AgentOrchestrator>, AppError>>;

/// The factory of the product.
pub fn agent_orchestrator_factory() -> AgentOrchestratorFactory {
    Rc::new(|options| {
        let orchestrator = Orchestrator::new(options).map_err(|e| e.into_app_error())?;
        Ok(Rc::new(orchestrator) as Rc<dyn AgentOrchestrator>)
    })
}
