//! The manager itself: its options, `delegate`, cancel and shutdown.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::{FrameworkKnowledge, VaultRegistry, WorkerToolMetadata};
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_config::config::config_types::types::strada::StradaDependencyConfig;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agents::multi::agent_types::AgentId;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationConfig, DelegationRequest, DelegationResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::rag::traits::IRAGPipeline;
use sb_contracts::{AppError, LocalFuture};
use sb_kernel::agent_core::routing::provider_router::ProviderRouter;
use sb_log::logger::{Meta, get_logger_safe};
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_knowledge::ModelIntelligenceLookup;
use sb_providers::agents::providers::provider_registry::ProviderCredential;
use sb_rt::{AbortReason, Emit, Task, all, race, set_timeout, start, yield_now};
use sb_security::security::user_authorized_paths::AuthorizedStore;
use sb_sqlite::Db;

use super::delegation_run::{ActiveDelegation, LeaseSource, OrchestratorFactory};
use crate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use crate::agents::multi::delegation::delegation_log::DelegationLog;
use crate::agents::multi::delegation::delegation_tool::{Delegator, GivenText};
use crate::agents::multi::delegation::tier_router::TierRouter;
use crate::agents::multi::shared_orchestrator_deps::SharedOrchestratorDeps;

/// `frameworkPromptGenerator?: () => FrameworkPromptGenerator | undefined`.
pub type FrameworkGetter = Rc<dyn Fn() -> Option<Rc<dyn FrameworkKnowledge>>>;
/// `getAgentBudgetCap?: (agentId) => number | undefined`.
pub type AgentBudgetCap = Rc<dyn Fn(&str) -> Option<f64>>;

/// How long `shutdown` waits for aborted delegations to commit their leases.
const DELEGATION_SHUTDOWN_SETTLE_MS: f64 = 10_000.0;

pub struct DelegationManagerOptions {
    /// One authorization store shared with the root orchestrator.
    pub authorized_paths_store: Option<Rc<RefCell<AuthorizedStore>>>,
    /// Live framework knowledge for the delegated orchestrator.
    pub framework_prompt_generator: Option<FrameworkGetter>,
    pub config: DelegationConfig,
    pub tier_router: Rc<TierRouter>,
    pub delegation_log: Rc<DelegationLog>,
    pub event_bus: Rc<dyn Emit<LearningEvent>>,
    pub budget_tracker: Rc<AgentBudgetTracker>,
    pub project_path: String,
    pub read_only: bool,
    pub default_language: Option<String>,
    pub stream_initial_timeout_ms: Option<f64>,
    pub stream_stall_timeout_ms: Option<f64>,
    pub streaming_enabled: Option<bool>,
    pub strada_deps: StradaDepsStatus,
    pub strada_config: Option<StradaDependencyConfig>,
    pub parent_tools: Vec<Rc<dyn ITool>>,
    /// The registry's live metadata map.
    pub tool_metadata_by_name: Rc<RefCell<LinkedHashMap<String, WorkerToolMetadata>>>,
    pub shared_orchestrator_deps: SharedOrchestratorDeps,
    pub api_keys: HashMap<String, String>,
    pub provider_credentials: Option<Vec<(String, ProviderCredential)>>,
    pub provider_base_urls: Option<Vec<(String, String)>>,
    pub provider_models: Option<Vec<(String, String)>>,
    pub provider_response_timeout_ms: Option<f64>,
    pub preferences_db_path: Option<String>,
    pub verified_local_providers: Vec<String>,
    /// The operator's configured provider chain, and whether it is exhaustive.
    pub provider_chain: Vec<String>,
    pub chain_is_exhaustive: bool,
    pub workspace_lease_manager: Option<Rc<dyn LeaseSource>>,
    pub provider_router: Option<Rc<ProviderRouter>>,
    pub vault_registry: Option<VaultRegistry>,
    pub vault_write_hook_budget_ms: Option<f64>,
    pub rag_pipeline: Option<Rc<dyn IRAGPipeline>>,
    pub model_intelligence: Option<Rc<dyn ModelIntelligenceLookup>>,
    /// The live per-agent budget cap (USD) of a parent agent; `None` skips the gate.
    pub get_agent_budget_cap: Option<AgentBudgetCap>,

    // What the original takes from the process.
    pub env: Env,
    pub provider_deps: ProviderDeps,
    pub provider_db: Db,
    pub provider_health: ProviderHealthRegistry,
    /// `new Orchestrator(..)`: [`super::orchestrator_factory`] unless a test stands in.
    pub create_orchestrator: OrchestratorFactory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShutdownReport {
    pub cancelled: usize,
    /// How many were still committing when the deadline hit.
    pub still_committing: usize,
}

pub struct DelegationManager {
    pub(super) opts: DelegationManagerOptions,
    /// Active delegations by sub-agent id.
    pub(super) active: RefCell<LinkedHashMap<String, Rc<ActiveDelegation>>>,
    /// Active delegation count per parent agent.
    pub(super) parent_concurrency: RefCell<HashMap<AgentId, f64>>,
    /// Seeded from the options, settable: the catalog service is built later.
    pub(super) model_intelligence: RefCell<Option<Rc<dyn ModelIntelligenceLookup>>>,
    pub(super) unified_budget_manager: RefCell<Option<Rc<UnifiedBudgetManager>>>,
    /// The order and strictness each sub-agent's `ProviderManager` was built with.
    #[cfg(test)]
    pub(super) built_with: RefCell<Vec<(Vec<String>, bool)>>,
}

impl DelegationManager {
    pub fn new(opts: DelegationManagerOptions) -> Rc<Self> {
        let model_intelligence = opts.model_intelligence.clone();
        Rc::new(DelegationManager {
            opts,
            active: RefCell::default(),
            parent_concurrency: RefCell::default(),
            model_intelligence: RefCell::new(model_intelligence),
            unified_budget_manager: RefCell::default(),
            #[cfg(test)]
            built_with: RefCell::default(),
        })
    }

    /// Synchronous delegation: spawns a sub-agent, waits for its result and returns it.
    pub fn delegate(
        self: &Rc<Self>,
        request: DelegationRequest,
    ) -> LocalFuture<'static, Result<DelegationResult, AppError>> {
        self.delegate_text(request, GivenText::default())
    }

    fn delegate_text(
        self: &Rc<Self>,
        request: DelegationRequest,
        given: GivenText,
    ) -> LocalFuture<'static, Result<DelegationResult, AppError>> {
        let manager = self.clone();
        Box::pin(async move {
            let permit = manager.prepare_request(&request)?;
            // The slot and the reservation are released inside, on every path.
            start(manager.execute_with_escalation(request, given, permit)).await
        })
    }

    /// Cancels a running delegation.
    pub fn cancel_delegation(&self, sub_agent_id: &str) -> Result<(), AppError> {
        let Some(delegation) = self.active.borrow().get(sub_agent_id).cloned() else {
            return Ok(());
        };
        delegation.cancelled.set(true);
        delegation.abort.abort(AbortReason::Aborted);
        self.opts.delegation_log.cancel(delegation.log_id)?;
        // The slot is released when the aborted run unwinds.
        self.cleanup(sub_agent_id);
        Ok(())
    }

    /// `(sub-agent id, type, started at)`, optionally of one parent.
    pub fn get_active_delegations(
        &self,
        parent_agent_id: Option<&str>,
    ) -> Vec<(String, String, f64)> {
        let parent = parent_agent_id.filter(|id| !id.is_empty());
        self.active
            .borrow()
            .iter()
            .filter(|(_, d)| parent.is_none_or(|p| d.parent_agent_id == p))
            .map(|(id, d)| (id.clone(), d.r#type.clone(), d.started_at))
            .collect()
    }

    /// Cancels all active delegations, waits (bounded) for their lease commits, then disposes
    /// the lease manager.
    pub fn shutdown(
        self: &Rc<Self>,
        settle_timeout_ms: Option<f64>,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let report = start(self.shutdown_and_report(settle_timeout_ms));
        Box::pin(async move {
            report.await?;
            Ok(())
        })
    }

    /// [`Self::shutdown`] with its measurement.
    pub fn shutdown_and_report(
        self: &Rc<Self>,
        settle_timeout_ms: Option<f64>,
    ) -> LocalFuture<'static, Result<ShutdownReport, AppError>> {
        let manager = self.clone();
        let settle_timeout_ms = settle_timeout_ms.unwrap_or(DELEGATION_SHUTDOWN_SETTLE_MS);
        Box::pin(async move {
            let in_flight: Vec<Task<()>> = manager
                .active
                .borrow()
                .values()
                .map(|d| d.settled.clone())
                .collect();
            let ids: Vec<String> = manager.active.borrow().keys().cloned().collect();
            for id in ids {
                manager.cancel_delegation(&id)?;
            }

            let cancelled = in_flight.len();
            let mut still_committing = 0;
            if cancelled > 0 {
                let deadline: Task<bool> = Task::pending();
                let expire = deadline.clone();
                let timer = set_timeout(settle_timeout_ms, move || expire.settle(true));
                timer.unref();
                let settled_count = Rc::new(Cell::new(0));
                let tracked: Vec<Task<()>> = in_flight
                    .iter()
                    .map(|task| {
                        let done: Task<()> = Task::pending();
                        let (count, finish) = (settled_count.clone(), done.clone());
                        task.react(move |()| {
                            count.set(count.get() + 1);
                            finish.settle(());
                        });
                        done
                    })
                    .collect();
                let everything: Task<bool> = Task::pending();
                let finish = everything.clone();
                all(tracked).react(move |_| finish.settle(false));
                let deadline_hit = race(vec![everything, deadline]).await.value;
                timer.clear();
                if deadline_hit {
                    still_committing = cancelled - settled_count.get();
                    let mut meta = Meta::new();
                    meta.insert("settleTimeoutMs", settle_timeout_ms);
                    meta.insert("cancelled", cancelled as f64);
                    meta.insert("stillCommitting", still_committing as f64);
                    let _ = get_logger_safe().warn(
                        "Delegation shutdown deadline reached with lease commits still running — their workspaces stay on disk for orphan salvage on the next start",
                        Some(meta),
                    );
                }
            }

            match &manager.opts.workspace_lease_manager {
                Some(leases) => start(leases.dispose()).await,
                None => yield_now().await,
            }
            Ok(ShutdownReport {
                cancelled,
                still_committing,
            })
        })
    }

    pub(super) fn cleanup(&self, sub_agent_id: &str) {
        // Only the active entry: the concurrency slot is the escalation's to release.
        self.active.borrow_mut().remove(sub_agent_id);
    }
}

impl Delegator for DelegationManager {
    fn delegate(
        self: Rc<Self>,
        request: DelegationRequest,
    ) -> LocalFuture<'static, Result<DelegationResult, AppError>> {
        DelegationManager::delegate(&self, request)
    }

    fn delegate_given(
        self: Rc<Self>,
        request: DelegationRequest,
        given: GivenText,
    ) -> LocalFuture<'static, Result<DelegationResult, AppError>> {
        self.delegate_text(request, given)
    }
}
