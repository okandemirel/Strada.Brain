//! `agents/multi/agent-manager.ts`: one agent per chat, created on first use, evicted when idle,
//! with burst batching of queued messages and background memory re-embedding.

mod burst;
#[cfg(test)]
mod embedding_tests;
mod eviction;
mod factory;
mod lifecycle;
mod live_pool;
mod memory_maintenance;
mod types;

pub use crate::agents::multi::shared_orchestrator_deps::SharedOrchestratorDeps;
pub use lifecycle::{
    AgentManager, AgentManagerOptions, AgentTaskView, BackgroundTaskSubmitter, TaskControlView,
};
pub use sb_agent::agents::orchestrator::OrchestratorOptions;
pub use types::{
    AgentManagerError, AgentOrchestrator, AgentOrchestratorFactory, DelegationToolFactory,
    MemoryConfig, ToolRegistryLike, agent_orchestrator_factory,
};
