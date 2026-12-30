//! `agents/multi/delegation/delegation-manager.ts`: the life of a sub-agent. Spawns an
//! orchestrator on a tier-resolved provider, bounds concurrency, escalates, keeps the log and
//! bills the parent.

mod admission;
mod billing;
#[cfg(test)]
mod chain_scope_tests;
mod delegation_run;
mod escalation;
mod lease_publication;
#[cfg(test)]
mod manager_tests;
mod provider_resolver;
#[cfg(test)]
mod slot_tests;
mod sub_agent_providers;
mod supervisor;

pub use delegation_run::{
    DELEGATION_ABORT_GRACE_MS, DelegateOrchestrator, LeaseSource, OrchestratorFactory,
    orchestrator_factory,
};
pub use provider_resolver::ResolvedDelegationProviderConfig;
pub use supervisor::{
    AgentBudgetCap, DelegationManager, DelegationManagerOptions, FrameworkGetter, ShutdownReport,
};
