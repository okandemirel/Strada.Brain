//! The `DaemonContext` of `daemon/daemon-cli.ts` (lines 64-107): the handles the dashboard's
//! `strada daemon …` routes act on. Where the original names an interface, or where a route
//! only needs a few calls of a class, the handle is a trait; the classes implement it here.

use std::rc::Rc;

use sb_budget::daemon::budget::budget_tracker::BudgetTracker;
use sb_contracts::config::subsystem_config_types::{ChainResilienceConfig, DaemonConfig};
use sb_contracts::daemon::reporting::notification_types::{
    NotificationHistoryEntry, NotificationOutcome, NotificationPayload, UrgencyLevel,
};
use sb_contracts::memory::manager::IMemoryManager;
use sb_contracts::{AppError, LocalFuture};
use sb_daemon::daemon::deployment::deployment_executor::DeploymentExecutor;
use sb_daemon::daemon::deployment::deployment_types::ReadinessResult;
use sb_daemon::daemon::deployment::readiness_checker::ReadinessChecker;
use sb_daemon::daemon::heartbeat_loop::{DaemonStatus, HeartbeatLoop, TriggerFireOutcome};
use sb_daemon::daemon::propose_deployment::{DeployProposalOutcome, propose_deployment};
use sb_daemon::daemon::reporting::digest_reporter::{DigestDelivery, DigestReporter};
use sb_daemon::daemon::reporting::notification_router::NotificationRouter;
use sb_daemon::daemon::resilience::circuit_breaker::CircuitBreaker;
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::deploy_trigger::DeployTrigger;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::agent_manager::AgentManager;
use sb_orchestrate::agents::multi::delegation::delegation_log::DelegationLog;
use sb_orchestrate::agents::multi::delegation::delegation_manager::DelegationManager;
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_records::daemon::daemon_storage::DaemonStorage;

/// What the routes and the digest preview ask of the heartbeat loop.
pub trait DaemonHeartbeat {
    fn is_running(&self) -> bool;
    fn start(&self) -> Result<(), AppError>;
    fn stop(&self) -> Result<(), AppError>;
    fn get_daemon_status(&self) -> Result<DaemonStatus, AppError>;
    fn get_circuit_breaker(&self, name: &JsString) -> Option<Rc<CircuitBreaker>>;
    fn fire_now(&self, name: &JsString) -> Result<TriggerFireOutcome, AppError>;
    /// `proposeDeployment(daemon, readiness)`.
    fn propose_deployment(
        &self,
        trigger: Option<&DeployTrigger>,
        readiness: ReadinessResult,
    ) -> Result<DeployProposalOutcome, AppError>;
}

fn failed(error: impl std::fmt::Display) -> AppError {
    AppError::new(error.to_string())
}

impl DaemonHeartbeat for HeartbeatLoop {
    fn is_running(&self) -> bool {
        HeartbeatLoop::is_running(self)
    }
    fn start(&self) -> Result<(), AppError> {
        HeartbeatLoop::start(self).map_err(failed)
    }
    fn stop(&self) -> Result<(), AppError> {
        HeartbeatLoop::stop(self).map_err(failed)
    }
    fn get_daemon_status(&self) -> Result<DaemonStatus, AppError> {
        HeartbeatLoop::get_daemon_status(self).map_err(failed)
    }
    // Trigger names are read from a file, so none holds half of a character.
    fn get_circuit_breaker(&self, name: &JsString) -> Option<Rc<CircuitBreaker>> {
        HeartbeatLoop::get_circuit_breaker(self, &name.to_utf8()?)
    }
    fn fire_now(&self, name: &JsString) -> Result<TriggerFireOutcome, AppError> {
        let Some(name) = name.to_utf8() else {
            return Ok(TriggerFireOutcome::NotFound);
        };
        HeartbeatLoop::fire_now(self, &name, None).map_err(failed)
    }
    fn propose_deployment(
        &self,
        trigger: Option<&DeployTrigger>,
        readiness: ReadinessResult,
    ) -> Result<DeployProposalOutcome, AppError> {
        propose_deployment(self, trigger, readiness).map_err(failed)
    }
}

/// `NotificationRouter` as the routes use it.
pub trait DaemonNotifications {
    fn get_history(
        &self,
        limit: f64,
        level: Option<UrgencyLevel>,
    ) -> Result<Vec<NotificationHistoryEntry>, AppError>;
    fn notify(
        &self,
        payload: NotificationPayload,
    ) -> LocalFuture<'static, Result<NotificationOutcome, AppError>>;
}

impl DaemonNotifications for NotificationRouter {
    fn get_history(
        &self,
        limit: f64,
        level: Option<UrgencyLevel>,
    ) -> Result<Vec<NotificationHistoryEntry>, AppError> {
        NotificationRouter::get_history(self, limit, level).map_err(failed)
    }
    fn notify(
        &self,
        payload: NotificationPayload,
    ) -> LocalFuture<'static, Result<NotificationOutcome, AppError>> {
        let router = self.clone();
        Box::pin(async move { router.notify(payload).await.map_err(failed) })
    }
}

/// `DigestReporter` as the routes use it.
pub trait DaemonDigest {
    fn preview_digest(&self) -> Result<JsString, AppError>;
    fn send_digest(&self) -> LocalFuture<'static, Result<DigestDelivery, AppError>>;
}

impl DaemonDigest for DigestReporter {
    fn preview_digest(&self) -> Result<JsString, AppError> {
        DigestReporter::preview_digest(self).map_err(failed)
    }
    fn send_digest(&self) -> LocalFuture<'static, Result<DigestDelivery, AppError>> {
        let reporter = self.clone();
        Box::pin(async move { reporter.send_digest().await.map_err(failed) })
    }
}

/// `AgentManager` as the routes use it.
pub trait DaemonAgents {
    fn stop_agent(
        self: Rc<Self>,
        id: String,
        force: bool,
    ) -> LocalFuture<'static, Result<(), AppError>>;
    fn start_agent(self: Rc<Self>, id: String) -> LocalFuture<'static, Result<(), AppError>>;
    fn set_budget_cap(&self, id: &str, cap_usd: f64) -> Result<(), AppError>;
}

impl DaemonAgents for AgentManager {
    fn stop_agent(
        self: Rc<Self>,
        id: String,
        force: bool,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(AgentManager::stop_agent(self, id, force))
    }
    fn start_agent(self: Rc<Self>, id: String) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(AgentManager::start_agent(self, id))
    }
    fn set_budget_cap(&self, id: &str, cap_usd: f64) -> Result<(), AppError> {
        AgentManager::set_budget_cap(self, id, cap_usd)
    }
}

/// The consolidation engine; its answers as the objects the original returns.
pub trait DaemonConsolidation {
    fn get_stats(&self) -> Result<Value, AppError>;
    fn preview(&self) -> LocalFuture<'static, Result<Object, AppError>>;
    /// `runCycle(new AbortController().signal)`.
    fn run_cycle(&self) -> LocalFuture<'static, Result<Value, AppError>>;
    fn undo(&self, log_id: JsString) -> LocalFuture<'static, Result<(), AppError>>;
}

/// `DaemonContext.deployTrigger` and the readiness it takes.
pub trait DaemonReadiness {
    fn check_readiness(
        &self,
        force: bool,
    ) -> LocalFuture<'static, Result<ReadinessResult, AppError>>;
}

impl DaemonReadiness for ReadinessChecker {
    fn check_readiness(
        &self,
        force: bool,
    ) -> LocalFuture<'static, Result<ReadinessResult, AppError>> {
        let pending = ReadinessChecker::check_readiness(self, force);
        Box::pin(async move { pending.await.map_err(failed) })
    }
}

/// Context for the daemon commands, handed over once the daemon is up.
#[derive(Clone)]
pub struct DaemonContext {
    pub heartbeat_loop: Rc<dyn DaemonHeartbeat>,
    pub registry: Rc<TriggerRegistry>,
    pub budget_tracker: Rc<BudgetTracker>,
    pub approval_queue: Rc<ApprovalQueue>,
    pub storage: Rc<DaemonStorage>,
    pub config: Rc<DaemonConfig>,
    pub digest_reporter: Option<Rc<dyn DaemonDigest>>,
    pub notification_router: Option<Rc<dyn DaemonNotifications>>,
    pub memory_manager: Option<Rc<dyn IMemoryManager>>,
    pub learning_storage: Option<Rc<LearningStorage>>,
    pub chain_resilience_config: Option<ChainResilienceConfig>,
    pub agent_manager: Option<Rc<dyn DaemonAgents>>,
    pub agent_budget_tracker: Option<Rc<AgentBudgetTracker>>,
    pub delegation_manager: Option<Rc<DelegationManager>>,
    pub delegation_log: Option<Rc<DelegationLog>>,
    pub tier_router: Option<Rc<TierRouter>>,
    pub consolidation_engine: Option<Rc<dyn DaemonConsolidation>>,
    pub deployment_executor: Option<Rc<DeploymentExecutor>>,
    pub readiness_checker: Option<Rc<dyn DaemonReadiness>>,
    /// The registered deploy-readiness trigger; a proposal is its fire.
    pub deploy_trigger: Option<DeployTrigger>,
}
