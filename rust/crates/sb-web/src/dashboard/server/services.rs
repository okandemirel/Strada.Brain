//! The services the server is built with and given later, and the snapshot of them a
//! request's handlers read.

use std::rc::Rc;

use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::config::subsystem_config_types::ChainResilienceConfig;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_contracts::memory::manager::IMemoryManager;
use sb_contracts::traits::UpdateControl;
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::webhook_trigger::{
    WebhookRateLimiter, WebhookTrigger, parse_rate_limit,
};
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::json::{self, Object, Value};
use sb_learning::learning::runtime_artifact_manager::RuntimeArtifactManager;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_records::identity::identity_state::IdentityStateManager;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::{BusListener, Handled};
use sb_security::security::rate_limiter::RateLimiter;
use sb_values::common::capability_contract::BootReport;

use super::super::canvas_storage::CanvasStorage;
use super::super::json_views;
use super::super::monitor_routes::MonitorActivityEntry;
use super::super::server_types::{
    DashboardAgentBudgetTracker, DashboardAgentManager, DashboardConsolidationEngine,
    DashboardDelegationLog, DashboardDelegationManager, DashboardDeploymentExecutor,
    DashboardEmbeddingStatusProvider, DashboardOrchestratorSessions, DashboardProviderManager,
    DashboardProviderRouter, DashboardReadinessChecker, DashboardSkillManager, DashboardSoulLoader,
    DashboardTaskManager, DashboardToolRegistry, DashboardUserProfileStore, RouteContext,
};
use super::super::server_vault_routes::{VaultFactory, WsBroadcaster, wire_vault_updates_to_ws};
use super::super::websocket_server::WebSocketDashboardServer;
use super::DashboardServer;
use crate::daemon::daemon_cli::{DaemonContext, DaemonHeartbeat};

/// Every service that is set after construction. A route answers for a missing one.
#[derive(Default)]
pub(super) struct Services {
    pub memory_manager: Option<Rc<dyn IMemoryManager>>,
    pub channel: Option<Rc<dyn IChannelAdapter>>,
    metrics_storage: Option<Rc<MetricsStorage>>,
    learning_storage: Option<Rc<LearningStorage>>,
    runtime_artifact_manager: Option<Rc<RuntimeArtifactManager>>,
    project_scope_fingerprint: Option<String>,
    goal_storage: Option<Rc<GoalStorage>>,
    daemon_heartbeat_loop: Option<Rc<dyn DaemonHeartbeat>>,
    daemon_registry: Option<Rc<TriggerRegistry>>,
    daemon_approval_queue: Option<Rc<ApprovalQueue>>,
    webhook_triggers: Option<Vec<(String, Rc<WebhookTrigger>)>>,
    webhook_secret: Option<String>,
    webhook_rate_limiter: Option<Rc<WebhookRateLimiter>>,
    identity_manager: Option<Rc<std::cell::RefCell<IdentityStateManager>>>,
    capability_manifest: Option<String>,
    daemon_storage: Option<Rc<DaemonStorage>>,
    rate_limiter: Option<Rc<RateLimiter>>,
    history_depth: Option<f64>,
    trigger_fire_retention_days: Option<f64>,
    startup_notices: Vec<String>,
    boot_report: Option<BootReport>,
    auto_updater: Option<Rc<dyn UpdateControl>>,
    daemon_cli_context: Option<Rc<DaemonContext>>,
    chain_resilience_config: Option<ChainResilienceConfig>,
    agent_manager: Option<Rc<dyn DashboardAgentManager>>,
    agent_budget_tracker: Option<Rc<dyn DashboardAgentBudgetTracker>>,
    delegation_log: Option<Rc<dyn DashboardDelegationLog>>,
    delegation_manager: Option<Rc<dyn DashboardDelegationManager>>,
    consolidation_engine: Option<Rc<dyn DashboardConsolidationEngine>>,
    deployment_executor: Option<Rc<dyn DashboardDeploymentExecutor>>,
    readiness_checker: Option<Rc<dyn DashboardReadinessChecker>>,
    strada_deps: Option<StradaDepsStatus>,
    tool_registry: Option<Rc<dyn DashboardToolRegistry>>,
    orchestrator_sessions: Option<Rc<dyn DashboardOrchestratorSessions>>,
    soul_loader: Option<Rc<dyn DashboardSoulLoader>>,
    config_snapshot: Option<Rc<dyn Fn() -> Object>>,
    provider_manager: Option<Rc<dyn DashboardProviderManager>>,
    llm_provider: Option<Rc<dyn IAIProvider>>,
    user_profile_store: Option<Rc<dyn DashboardUserProfileStore>>,
    embedding_status_provider: Option<Rc<dyn DashboardEmbeddingStatusProvider>>,
    task_manager: Option<Rc<dyn DashboardTaskManager>>,
    provider_router: Option<Rc<dyn DashboardProviderRouter>>,
    workspace_bus: Option<WorkspaceBus>,
    canvas_storage: Option<Rc<CanvasStorage>>,
    project_root: Option<String>,
    skill_manager: Option<Rc<dyn DashboardSkillManager>>,
    vault_registry: Option<VaultRegistry>,
    vault_factory: Option<Rc<dyn VaultFactory>>,
    unified_budget_manager: Option<Rc<UnifiedBudgetManager>>,
}

/// `registerServices`.
#[derive(Default)]
pub struct CoreServices {
    pub memory_manager: Option<Rc<dyn IMemoryManager>>,
    pub channel: Option<Rc<dyn IChannelAdapter>>,
    pub metrics_storage: Option<Rc<MetricsStorage>>,
    pub learning_storage: Option<Rc<LearningStorage>>,
    pub runtime_artifact_manager: Option<Rc<RuntimeArtifactManager>>,
    pub project_scope_fingerprint: Option<String>,
    pub goal_storage: Option<Rc<GoalStorage>>,
    pub chain_resilience_config: Option<ChainResilienceConfig>,
}

/// `registerAgentServices`.
#[derive(Default)]
pub struct AgentServices {
    pub agent_manager: Option<Rc<dyn DashboardAgentManager>>,
    pub agent_budget_tracker: Option<Rc<dyn DashboardAgentBudgetTracker>>,
}

/// `registerConsolidationDeploymentServices`.
#[derive(Default)]
pub struct ConsolidationServices {
    pub consolidation_engine: Option<Rc<dyn DashboardConsolidationEngine>>,
    pub deployment_executor: Option<Rc<dyn DashboardDeploymentExecutor>>,
    pub readiness_checker: Option<Rc<dyn DashboardReadinessChecker>>,
}

/// `registerExtendedServices`.
#[derive(Default)]
pub struct ExtendedServices {
    pub tool_registry: Option<Rc<dyn DashboardToolRegistry>>,
    pub orchestrator_sessions: Option<Rc<dyn DashboardOrchestratorSessions>>,
    pub soul_loader: Option<Rc<dyn DashboardSoulLoader>>,
    pub config_snapshot: Option<Rc<dyn Fn() -> Object>>,
    pub provider_manager: Option<Rc<dyn DashboardProviderManager>>,
    pub llm_provider: Option<Rc<dyn IAIProvider>>,
    pub user_profile_store: Option<Rc<dyn DashboardUserProfileStore>>,
    pub embedding_status_provider: Option<Rc<dyn DashboardEmbeddingStatusProvider>>,
    pub task_manager: Option<Rc<dyn DashboardTaskManager>>,
    pub strada_deps: Option<StradaDepsStatus>,
    pub boot_report: Option<BootReport>,
}

/// `setDaemonContext`. It is called more than once, and only what is given replaces.
#[derive(Default)]
pub struct DaemonWiring {
    pub heartbeat_loop: Option<Rc<dyn DaemonHeartbeat>>,
    pub registry: Option<Rc<TriggerRegistry>>,
    pub approval_queue: Option<Rc<ApprovalQueue>>,
    /// In insertion order.
    pub webhook_triggers: Option<Vec<(String, Rc<WebhookTrigger>)>>,
    pub webhook_secret: Option<String>,
    pub webhook_rate_limit: Option<String>,
    pub identity_manager: Option<Rc<std::cell::RefCell<IdentityStateManager>>>,
    pub capability_manifest: Option<String>,
    pub startup_notices: Option<Vec<String>>,
    pub daemon_storage: Option<Rc<DaemonStorage>>,
    pub history_depth: Option<f64>,
    pub trigger_fire_retention_days: Option<f64>,
    pub boot_report: Option<BootReport>,
    pub auto_updater: Option<Rc<dyn UpdateControl>>,
    pub cli_context: Option<Rc<DaemonContext>>,
}

/// `target = given ?? target`.
fn keep<T>(target: &mut Option<T>, given: Option<T>) {
    if given.is_some() {
        *target = given;
    }
}

/// Owner list W10-12: the vault updates' broadcaster over the WebSocket server.
struct VaultBroadcast(WebSocketDashboardServer);

impl WsBroadcaster for VaultBroadcast {
    fn broadcast(&self, raw: &str) -> Result<(), AppError> {
        let message = json::parse(raw).map_err(|e| {
            let mut error = AppError::new(e.to_string());
            error.name = "SyntaxError".to_owned();
            error
        })?;
        let mut out = Object::new();
        for key in ["type", "payload"] {
            if let Some(value) = message.as_object().and_then(|m| m.get(key)) {
                out.insert(key, value.clone());
            }
        }
        self.0.broadcast_authenticated(out);
        Ok(())
    }
}

impl DashboardServer {
    pub fn register_services(&self, given: CoreServices) {
        let mut s = self.0.services.borrow_mut();
        keep(&mut s.memory_manager, given.memory_manager);
        keep(&mut s.channel, given.channel);
        keep(&mut s.metrics_storage, given.metrics_storage);
        keep(&mut s.learning_storage, given.learning_storage);
        keep(
            &mut s.runtime_artifact_manager,
            given.runtime_artifact_manager,
        );
        keep(
            &mut s.project_scope_fingerprint,
            given.project_scope_fingerprint,
        );
        keep(&mut s.goal_storage, given.goal_storage);
        keep(
            &mut s.chain_resilience_config,
            given.chain_resilience_config,
        );
    }

    pub fn register_agent_services(&self, given: AgentServices) {
        let mut s = self.0.services.borrow_mut();
        keep(&mut s.agent_manager, given.agent_manager);
        keep(&mut s.agent_budget_tracker, given.agent_budget_tracker);
    }

    pub fn register_delegation_services(
        &self,
        log: Rc<dyn DashboardDelegationLog>,
        manager: Rc<dyn DashboardDelegationManager>,
    ) {
        let mut s = self.0.services.borrow_mut();
        s.delegation_log = Some(log);
        s.delegation_manager = Some(manager);
    }

    pub fn register_consolidation_deployment_services(&self, given: ConsolidationServices) {
        let mut s = self.0.services.borrow_mut();
        keep(&mut s.consolidation_engine, given.consolidation_engine);
        keep(&mut s.deployment_executor, given.deployment_executor);
        keep(&mut s.readiness_checker, given.readiness_checker);
    }

    pub fn register_extended_services(&self, given: ExtendedServices) {
        let mut s = self.0.services.borrow_mut();
        keep(&mut s.tool_registry, given.tool_registry);
        keep(&mut s.orchestrator_sessions, given.orchestrator_sessions);
        keep(&mut s.soul_loader, given.soul_loader);
        keep(&mut s.config_snapshot, given.config_snapshot);
        keep(&mut s.provider_manager, given.provider_manager);
        keep(&mut s.llm_provider, given.llm_provider);
        keep(&mut s.user_profile_store, given.user_profile_store);
        keep(
            &mut s.embedding_status_provider,
            given.embedding_status_provider,
        );
        keep(&mut s.task_manager, given.task_manager);
        keep(&mut s.strada_deps, given.strada_deps);
        keep(&mut s.boot_report, given.boot_report);
    }

    /// The model the boot gave the dashboard.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn wired_llm_provider(&self) -> Option<Rc<dyn IAIProvider>> {
        self.0.services.borrow().llm_provider.clone()
    }

    /// The services a registration filled.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn wired_services_for_tests(&self) -> Vec<&'static str> {
        let s = self.0.services.borrow();
        [
            ("agentManager", s.agent_manager.is_some()),
            ("agentBudgetTracker", s.agent_budget_tracker.is_some()),
            ("delegationLog", s.delegation_log.is_some()),
            ("delegationManager", s.delegation_manager.is_some()),
            ("consolidationEngine", s.consolidation_engine.is_some()),
            ("deploymentExecutor", s.deployment_executor.is_some()),
            ("readinessChecker", s.readiness_checker.is_some()),
            ("toolRegistry", s.tool_registry.is_some()),
            ("taskManager", s.task_manager.is_some()),
            ("orchestratorSessions", s.orchestrator_sessions.is_some()),
            ("soulLoader", s.soul_loader.is_some()),
            ("configSnapshot", s.config_snapshot.is_some()),
            ("providerManager", s.provider_manager.is_some()),
            ("bootReport", s.boot_report.is_some()),
            ("providerRouter", s.provider_router.is_some()),
        ]
        .into_iter()
        .filter_map(|(name, set)| set.then_some(name))
        .collect()
    }

    /// The task manager a registration gave.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn wired_task_manager_for_tests(&self) -> Option<Rc<dyn DashboardTaskManager>> {
        self.0.services.borrow().task_manager.clone()
    }

    /// The delegation log and manager a registration gave.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn wired_delegation_for_tests(
        &self,
    ) -> Option<(
        Rc<dyn DashboardDelegationLog>,
        Rc<dyn DashboardDelegationManager>,
    )> {
        let s = self.0.services.borrow();
        s.delegation_log.clone().zip(s.delegation_manager.clone())
    }

    pub fn set_provider_router(&self, router: Rc<dyn DashboardProviderRouter>) {
        self.0.services.borrow_mut().provider_router = Some(router);
    }

    pub fn set_daemon_context(&self, given: DaemonWiring) {
        let mut s = self.0.services.borrow_mut();
        keep(&mut s.daemon_heartbeat_loop, given.heartbeat_loop);
        keep(&mut s.daemon_registry, given.registry);
        keep(&mut s.daemon_approval_queue, given.approval_queue);
        keep(&mut s.webhook_triggers, given.webhook_triggers);
        keep(
            &mut s.webhook_secret,
            given.webhook_secret.filter(|t| !t.is_empty()),
        );
        if let Some(rate) = given.webhook_rate_limit.filter(|t| !t.is_empty()) {
            let limit = parse_rate_limit(&rate);
            s.webhook_rate_limiter = Some(Rc::new(WebhookRateLimiter::new(
                limit.max_requests,
                limit.window_ms,
            )));
        }
        keep(&mut s.identity_manager, given.identity_manager);
        keep(&mut s.capability_manifest, given.capability_manifest);
        if let Some(notices) = given.startup_notices {
            let mut unique: Vec<String> = Vec::new();
            for notice in notices {
                if !notice.is_empty() && !unique.contains(&notice) {
                    unique.push(notice);
                }
            }
            s.startup_notices = unique;
        }
        keep(&mut s.daemon_storage, given.daemon_storage);
        keep(&mut s.history_depth, given.history_depth);
        keep(
            &mut s.trigger_fire_retention_days,
            given.trigger_fire_retention_days,
        );
        keep(&mut s.boot_report, given.boot_report);
        keep(&mut s.auto_updater, given.auto_updater);
        keep(&mut s.daemon_cli_context, given.cli_context);
    }

    /// The running limiter, so that the settings route changes what is enforced.
    pub fn set_rate_limiter(&self, limiter: Rc<RateLimiter>) {
        self.0.services.borrow_mut().rate_limiter = Some(limiter);
    }

    /// Owner list W10-08: fills the activity log the monitor reads answer from.
    pub fn set_workspace_bus(&self, bus: WorkspaceBus) {
        let log = self.0.monitor_activity_log.clone();
        let listener: BusListener<WorkspaceEvent> = Rc::new(move |event: &WorkspaceEvent| {
            if let WorkspaceEvent::MonitorAgentActivity(activity) = event {
                log.push(MonitorActivityEntry {
                    task_id: activity.task_id.clone(),
                    action: activity.action.clone(),
                    tool: activity.tool.clone(),
                    detail: activity.detail.clone(),
                    timestamp: activity.timestamp,
                    conversation_id: activity.conversation_id.clone(),
                });
            }
            Handled::Done(Ok(()))
        });
        bus.on("monitor:agent_activity", &listener);
        self.0.services.borrow_mut().workspace_bus = Some(bus);
    }

    /// `dashboard["identityManager"]` is set.
    pub fn has_identity_manager(&self) -> bool {
        self.0.services.borrow().identity_manager.is_some()
    }

    pub fn set_canvas_storage(&self, storage: Rc<CanvasStorage>) {
        self.0.services.borrow_mut().canvas_storage = Some(storage);
    }

    pub fn set_project_root(&self, path: String) {
        self.0.services.borrow_mut().project_root = Some(path);
    }

    pub fn register_skill_manager(&self, manager: Rc<dyn DashboardSkillManager>) {
        self.0.services.borrow_mut().skill_manager = Some(manager);
    }

    /// Owner list W10-12.
    pub fn register_vault_registry(&self, registry: VaultRegistry) -> Result<(), AppError> {
        self.0.services.borrow_mut().vault_registry = Some(registry);
        self.wire_vault_ws_updates()
    }

    pub fn register_vault_factory(&self, factory: Rc<dyn VaultFactory>) {
        self.0.services.borrow_mut().vault_factory = Some(factory);
    }

    /// Owner list W10-12.
    pub fn set_ws_server(&self, ws: WebSocketDashboardServer) -> Result<(), AppError> {
        *self.0.ws_server.borrow_mut() = Some(ws);
        self.push_budget_snapshots();
        self.wire_vault_ws_updates()
    }

    pub(super) fn unwire_vault_updates(&self) {
        let off = self.0.vault_ws_unsubscribe.borrow_mut().take();
        if let Some(off) = off {
            off();
        }
    }

    fn wire_vault_ws_updates(&self) -> Result<(), AppError> {
        self.unwire_vault_updates();
        let registry = self.0.services.borrow().vault_registry.clone();
        let ws = self.0.ws_server.borrow().clone();
        let (Some(registry), Some(ws)) = (registry, ws) else {
            return Ok(());
        };
        let off = wire_vault_updates_to_ws(&registry, Rc::new(VaultBroadcast(ws)))?;
        *self.0.vault_ws_unsubscribe.borrow_mut() = Some(off);
        Ok(())
    }

    /// Owner list W10-12.
    pub fn set_unified_budget_manager(&self, manager: Rc<UnifiedBudgetManager>) {
        self.0.services.borrow_mut().unified_budget_manager = Some(manager);
        self.push_budget_snapshots();
    }

    fn push_budget_snapshots(&self) {
        let manager = self.0.services.borrow().unified_budget_manager.clone();
        let ws = self.0.ws_server.borrow().clone();
        if let (Some(manager), Some(ws)) = (manager, ws) {
            ws.set_get_budget_snapshot(Rc::new(move || {
                let snapshot = manager.get_snapshot().ok()?;
                Some(json_views::budget_snapshot(&snapshot))
            }));
        }
    }

    /// What a request's handlers see.
    pub(super) fn build_route_context(&self) -> RouteContext {
        let inner = &self.0;
        let s = inner.services.borrow();
        let config = s.config_snapshot.clone();
        RouteContext {
            memory_manager: s.memory_manager.clone(),
            channel: s.channel.clone(),
            metrics_storage: s.metrics_storage.clone(),
            learning_storage: s.learning_storage.clone(),
            runtime_artifact_manager: s.runtime_artifact_manager.clone(),
            project_scope_fingerprint: s.project_scope_fingerprint.clone(),
            goal_storage: s.goal_storage.clone(),
            metrics: inner.metrics.clone(),
            get_memory_stats: inner.get_memory_stats.clone(),
            daemon_heartbeat_loop: s.daemon_heartbeat_loop.clone(),
            daemon_registry: s.daemon_registry.clone(),
            daemon_approval_queue: s.daemon_approval_queue.clone(),
            webhook_triggers: s.webhook_triggers.clone(),
            webhook_secret: s.webhook_secret.clone(),
            webhook_rate_limiter: s.webhook_rate_limiter.clone(),
            vault_search_rate_limiter: Some(inner.vault_search_rate_limiter.clone()),
            dashboard_token: inner.dashboard_token.clone(),
            identity_manager: s.identity_manager.clone(),
            capability_manifest: s.capability_manifest.clone(),
            daemon_storage: s.daemon_storage.clone(),
            rate_limiter: s.rate_limiter.clone(),
            history_depth: s.history_depth.unwrap_or(10.0),
            trigger_fire_retention_days: s.trigger_fire_retention_days.unwrap_or(30.0),
            startup_notices: s.startup_notices.clone(),
            boot_report: s.boot_report.clone(),
            auto_updater: s.auto_updater.clone(),
            daemon_cli_context: s.daemon_cli_context.clone(),
            daemon_jobs: inner.daemon_jobs.clone(),
            chain_resilience_config: s.chain_resilience_config.clone(),
            agent_manager: s.agent_manager.clone(),
            agent_budget_tracker: s.agent_budget_tracker.clone(),
            delegation_log: s.delegation_log.clone(),
            delegation_manager: s.delegation_manager.clone(),
            consolidation_engine: s.consolidation_engine.clone(),
            deployment_executor: s.deployment_executor.clone(),
            readiness_checker: s.readiness_checker.clone(),
            strada_deps: s.strada_deps.clone(),
            tool_registry: s.tool_registry.clone(),
            orchestrator_sessions: s.orchestrator_sessions.clone(),
            soul_loader: s.soul_loader.clone(),
            config_snapshot: s.config_snapshot.clone(),
            provider_manager: s.provider_manager.clone(),
            llm_provider: s.llm_provider.clone(),
            user_profile_store: s.user_profile_store.clone(),
            embedding_status_provider: s.embedding_status_provider.clone(),
            task_manager: s.task_manager.clone(),
            provider_router: s.provider_router.clone(),
            workspace_bus: s.workspace_bus.clone(),
            monitor_activity_log: inner.monitor_activity_log.clone(),
            canvas_storage: s.canvas_storage.clone(),
            project_root: s.project_root.clone(),
            skill_manager: s.skill_manager.clone(),
            vault_registry: s.vault_registry.clone(),
            vault_factory: s.vault_factory.clone(),
            unified_budget_manager: s.unified_budget_manager.clone(),
            ws_server: inner
                .ws_server
                .borrow()
                .clone()
                .map(|ws| Rc::new(VaultBroadcast(ws)) as Rc<dyn WsBroadcaster>),
            last_model_refresh_ms: inner.last_model_refresh_ms.clone(),
            last_update_check_ms: inner.last_update_check_ms.clone(),
            get_autonomous_defaults: Rc::new(move || autonomous_defaults(config.as_deref())),
            env: Rc::new(inner.env.now()),
            machine: Some(inner.machine.clone()),
        }
    }
}

/// The default autonomous mode the configuration asks for.
fn autonomous_defaults(config: Option<&dyn Fn() -> Object>) -> (bool, f64) {
    let config = config.map_or_else(Object::new, |snapshot| snapshot());
    let hours = match config.get("autonomousDefaultHours") {
        Some(Value::Number(hours)) if hours.is_finite() => hours.trunc().clamp(1.0, 168.0),
        _ => 24.0,
    };
    let enabled = matches!(
        config.get("autonomousDefaultEnabled"),
        Some(Value::Bool(true))
    );
    (enabled, hours)
}
