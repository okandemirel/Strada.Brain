//! `dashboard/server-types.ts`: what the dashboard's route modules share.
//!
//! The structural interfaces of subsystems that only hand their data to the client give it as
//! JSON [`Value`]s, members in the order the original's objects hold them.

use std::collections::HashMap;
use std::rc::Rc;

use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::LocalFuture;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::providers::provider_types::ProviderDescriptor;
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::config::subsystem_config_types::ChainResilienceConfig;
use sb_contracts::memory::manager::IMemoryManager;
use sb_contracts::traits::UpdateControl;
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::webhook_trigger::{WebhookRateLimiter, WebhookTrigger};
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_learning::learning::runtime_artifact_manager::RuntimeArtifactManager;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_memory::memory::unified::user_profile_store::{AutonomousModeStore, UserProfileStore};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_records::identity::identity_state::IdentityStateManager;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_security::channels::web::instance_authorization::{HeaderValue, IncomingHttpHeaders};
use sb_security::security::rate_limiter::RateLimiter;
use sb_values::common::capability_contract::BootReport;

use super::canvas_storage::CanvasStorage;
use super::daemon_jobs::DaemonJobRegistry;
use super::monitor_routes::MonitorActivityLog;
use crate::daemon::daemon_cli::{DaemonContext, DaemonHeartbeat};
// `WsBroadcaster` is owner list W10-12.
use super::server_vault_routes::{VaultFactory, WsBroadcaster};
use super::websocket_server::GetMemoryStats;
use crate::channels::web::transport::http::{InvalidHeader, Request, Response};

/// The machine as the module-level functions of the original reach it.
#[derive(Clone)]
pub struct Machine {
    /// The environment, the programs and the database thread.
    pub world: sb_extensions::skills::World,
    /// The global `fetch` of the skill registry.
    pub registry_fetch: Rc<dyn sb_extensions::skills::skill_registry_client::RegistryFetch>,
}

/// Readiness check result for the /ready endpoint.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadinessCheck {
    /// "ok", "degraded" or "error".
    pub status: String,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadinessResponse {
    /// "ready", "degraded" or "not_ready".
    pub status: String,
    pub memory: ReadinessCheck,
    pub channel: ReadinessCheck,
    pub uptime: f64,
    pub timestamp: String,
}

impl ReadinessCheck {
    fn to_value(&self) -> Value {
        let mut out = Object::new();
        out.insert("status", self.status.clone());
        if let Some(detail) = &self.detail {
            out.insert("detail", detail.clone());
        }
        Value::Object(out)
    }
}

impl ReadinessResponse {
    pub fn to_value(&self) -> Value {
        let checks = object([
            ("memory", self.memory.to_value()),
            ("channel", self.channel.to_value()),
            ("uptime", Value::Number(self.uptime)),
        ]);
        object([
            ("status", self.status.clone().into()),
            ("checks", checks),
            ("timestamp", self.timestamp.clone().into()),
        ])
    }
}

/// `DashboardAgentManager`.
pub trait DashboardAgentManager {
    fn get_all_agents(&self) -> Result<Vec<Value>, sb_contracts::AppError>;
    fn get_active_count(&self) -> Result<f64, sb_contracts::AppError>;
}

/// `DashboardAgentBudgetTracker`.
pub trait DashboardAgentBudgetTracker {
    fn get_global_usage(&self, cap: Option<f64>) -> Result<Value, sb_contracts::AppError>;
    fn get_all_agent_usages(&self) -> Result<Vec<(String, f64)>, sb_contracts::AppError>;
}

/// `DashboardDelegationLog`.
pub trait DashboardDelegationLog {
    fn get_history(&self, limit: Option<f64>) -> Result<Vec<Value>, sb_contracts::AppError>;
    fn get_stats(&self) -> Result<Vec<Value>, sb_contracts::AppError>;
}

/// `DashboardDelegationManager`.
pub trait DashboardDelegationManager {
    fn get_active_delegations(
        &self,
        parent_agent_id: Option<&str>,
    ) -> Result<Vec<Value>, sb_contracts::AppError>;
}

/// `DashboardConsolidationEngine`.
pub trait DashboardConsolidationEngine {
    fn get_stats(&self) -> Result<Value, sb_contracts::AppError>;
}

/// `DashboardDeploymentExecutor`.
pub trait DashboardDeploymentExecutor {
    fn get_history(&self, limit: Option<f64>) -> Result<Vec<Value>, sb_contracts::AppError>;
    fn get_stats(&self) -> Result<Value, sb_contracts::AppError>;
}

/// `DashboardReadinessChecker`: the daemon context's readiness checker is the same object.
pub use crate::daemon::daemon_cli::DaemonReadiness as DashboardReadinessChecker;

/// `DashboardSkillManager`.
pub trait DashboardSkillManager {
    fn get_entries(
        &self,
    ) -> Result<Vec<sb_contracts::skills::types::SkillEntry>, sb_contracts::AppError>;
}

/// `DashboardToolRegistry`.
pub trait DashboardToolRegistry {
    fn get_all_tools(&self) -> Result<Vec<Value>, sb_contracts::AppError>;
    /// Sanitized at the route layer before being sent to clients. `None`: no such method.
    fn get_strada_mcp_runtime_status(
        &self,
    ) -> Option<
        Result<
            Option<sb_nodehost::core::strada_mcp_tool_loader::StradaMcpRuntimeStatus>,
            sb_contracts::AppError,
        >,
    > {
        None
    }
    /// On-demand Unity bridge reconnect. `None`: no such method.
    fn try_strada_mcp_reconnect(
        &self,
        _asked: Option<bool>,
    ) -> Option<LocalFuture<'static, Result<bool, sb_contracts::AppError>>> {
        None
    }
}

/// `DashboardOrchestratorSessions`: each session with its last activity and message count.
pub trait DashboardOrchestratorSessions {
    fn get_sessions(&self) -> Result<Vec<(String, f64, f64)>, sb_contracts::AppError>;
}

/// `DashboardSoulLoader`.
pub trait DashboardSoulLoader {
    fn get_content(&self) -> Result<String, sb_contracts::AppError>;
    fn get_active_profile(&self) -> Result<String, sb_contracts::AppError>;
    fn get_profiles(&self) -> Result<Vec<String>, sb_contracts::AppError>;
    fn get_channel_overrides(&self) -> Result<Vec<(String, String)>, sb_contracts::AppError>;
    fn switch_profile(
        &self,
        name: String,
    ) -> LocalFuture<'static, Result<bool, sb_contracts::AppError>>;
    fn save_profile(
        &self,
        name: String,
        content: String,
    ) -> LocalFuture<'static, Result<bool, sb_contracts::AppError>>;
    fn delete_profile(
        &self,
        name: String,
    ) -> LocalFuture<'static, Result<bool, sb_contracts::AppError>>;
}

/// `DashboardProviderRouter`. A method that answers `None` is one the router does not have.
pub trait DashboardProviderRouter {
    fn get_recent_decisions(
        &self,
        n: f64,
        identity_key: Option<&str>,
    ) -> Result<Vec<Value>, sb_contracts::AppError>;
    fn get_recent_execution_traces(
        &self,
        _n: f64,
        _identity_key: Option<&str>,
    ) -> Option<Result<Vec<Value>, sb_contracts::AppError>> {
        None
    }
    fn get_recent_phase_outcomes(
        &self,
        _n: f64,
        _identity_key: Option<&str>,
    ) -> Option<Result<Vec<Value>, sb_contracts::AppError>> {
        None
    }
    fn get_phase_scoreboard(
        &self,
        _n: f64,
        _identity_key: Option<&str>,
    ) -> Option<Result<Vec<Value>, sb_contracts::AppError>> {
        None
    }
    /// Whether the router has both `getDynamicModelRankings` and `getDynamicProfileSnapshots`.
    fn has_dynamic_scores(&self) -> bool {
        false
    }
    fn get_dynamic_model_rankings(
        &self,
        _workload: &str,
        _live_models: Option<&HashMap<String, Vec<String>>>,
    ) -> Option<Result<Vec<Value>, sb_contracts::AppError>> {
        None
    }
    fn get_dynamic_profile_snapshots(&self) -> Option<Result<Vec<Value>, sb_contracts::AppError>> {
        None
    }
    fn get_preset(&self) -> Result<String, sb_contracts::AppError>;
    /// "budget", "balanced" or "performance".
    fn set_preset(&self, preset: &str) -> Result<(), sb_contracts::AppError>;
}

/// `DashboardProviderManager`. A method that answers `None` is one the manager does not have.
pub trait DashboardProviderManager {
    fn list_available(&self) -> Result<Vec<Value>, sb_contracts::AppError>;
    fn list_execution_candidates(
        &self,
        _identity_key: Option<&str>,
    ) -> Option<Result<Vec<Value>, sb_contracts::AppError>> {
        None
    }
    fn list_available_with_models(
        &self,
    ) -> Option<LocalFuture<'static, Result<Vec<Value>, sb_contracts::AppError>>> {
        None
    }
    fn describe_available(
        &self,
    ) -> Option<Result<Vec<ProviderDescriptor>, sb_contracts::AppError>> {
        None
    }
    fn get_provider_capabilities(
        &self,
        _name: &str,
        _model: Option<&str>,
    ) -> Option<Result<Option<ProviderCapabilities>, sb_contracts::AppError>> {
        None
    }
    fn refresh_catalog(
        &self,
    ) -> Option<LocalFuture<'static, Result<Value, sb_contracts::AppError>>> {
        None
    }
    fn get_model_catalog_freshness(
        &self,
        _name: &str,
    ) -> Option<Result<Option<Value>, sb_contracts::AppError>> {
        None
    }
    fn get_active_info(&self, chat_id: &str) -> Result<Option<Value>, sb_contracts::AppError>;
    /// `chat_id` and `model` are what the request body held; `Value::Undefined` is no model.
    fn set_preference(
        &self,
        chat_id: Value,
        provider: JsString,
        model: Value,
        selection_mode: Option<String>,
    ) -> LocalFuture<'static, Result<(), sb_contracts::AppError>>;
}

/// `DashboardTaskManager`.
pub trait DashboardTaskManager {
    fn list_all_active_tasks(
        &self,
    ) -> Result<Vec<sb_contracts::tasks::types::Task>, sb_contracts::AppError>;
    fn count_active_foreground_tasks(
        &self,
        excluded_chat_ids: Option<&[String]>,
    ) -> Result<f64, sb_contracts::AppError>;
    /// `listRecoverableTasks?.(limit)`: nothing where the manager has no such method.
    fn list_recoverable_tasks(
        &self,
        _limit: f64,
    ) -> Result<Vec<sb_contracts::tasks::types::Task>, sb_contracts::AppError> {
        Ok(Vec::new())
    }
}

/// `DashboardUserProfileStore`. `get_profile` is that of [`AutonomousModeStore`].
pub trait DashboardUserProfileStore: AutonomousModeStore {
    /// `None`: the store has no `setActivePersona`.
    fn set_active_persona(
        &self,
        _chat_id: &JsString,
        _persona: &str,
    ) -> Option<Result<(), sb_contracts::AppError>> {
        None
    }
}

impl DashboardUserProfileStore for UserProfileStore {
    fn set_active_persona(
        &self,
        chat_id: &JsString,
        persona: &str,
    ) -> Option<Result<(), sb_contracts::AppError>> {
        // SQLite text is UTF-8: a lone surrogate is bound as U+FFFD.
        let chat_id = chat_id.to_string_lossy();
        let written = UserProfileStore::set_active_persona(self, &chat_id, persona);
        Some(written.map_err(|e| sb_contracts::AppError::new(e.to_string())))
    }
}

/// `DashboardEmbeddingStatusProvider`.
pub trait DashboardEmbeddingStatusProvider {
    fn get_status(&self) -> Result<Value, sb_contracts::AppError>;
}

/// Profile names that cannot be created or deleted via the API.
pub const SYSTEM_PROFILES: [&str; 4] = ["default", "casual", "formal", "minimal"];

/// `PROFILE_NAME_RE`: `/^[a-zA-Z0-9_-]+$/`.
pub fn is_profile_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Valid routing preset names.
pub const VALID_ROUTING_PRESETS: [&str; 3] = ["budget", "balanced", "performance"];

pub const NO_CACHE_HEADERS: [(&str, &str); 3] = [
    ("Cache-Control", "no-store, no-cache, must-revalidate"),
    ("Pragma", "no-cache"),
    ("Expires", "0"),
];

pub const DASHBOARD_IDENTITY_MAX_LENGTH: usize = 128;

pub fn resolve_dashboard_identity_key(
    chat_id: &str,
    user_id: Option<&str>,
    conversation_id: Option<&str>,
) -> String {
    for part in [user_id, conversation_id].into_iter().flatten() {
        let trimmed = sb_js::trim(part);
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    chat_id.to_owned()
}

/// `userId?.trim() || conversationId?.trim()` of a request body, as it was sent.
pub(super) fn identity_part(
    user_id: Option<JsString>,
    conversation_id: Option<JsString>,
) -> Option<JsString> {
    [user_id, conversation_id]
        .into_iter()
        .flatten()
        .map(|part| JsString::from_units(sb_js::trim_units(part.units()).to_vec()))
        .find(|part| !part.is_empty())
}

pub fn is_dashboard_identity_part_too_long(value: Option<&str>) -> bool {
    value.is_some_and(|value| sb_js::len16(value) > DASHBOARD_IDENTITY_MAX_LENGTH)
}

/// `PROVIDER_NAME_RE`: `/^[a-zA-Z0-9_-]{1,64}$/`.
pub fn is_provider_name(name: &str) -> bool {
    is_profile_name(name) && sb_js::len16(name) <= 64
}

/// Everything the route handlers reach the dashboard's collaborators by.
pub struct RouteContext {
    // Core services
    pub memory_manager: Option<Rc<dyn IMemoryManager>>,
    pub channel: Option<Rc<dyn IChannelAdapter>>,
    pub metrics_storage: Option<Rc<MetricsStorage>>,
    pub learning_storage: Option<Rc<LearningStorage>>,
    pub runtime_artifact_manager: Option<Rc<RuntimeArtifactManager>>,
    pub project_scope_fingerprint: Option<String>,
    pub goal_storage: Option<Rc<GoalStorage>>,
    pub metrics: Rc<MetricsCollector>,
    /// Total entries, and whether there is an analysis cache.
    pub get_memory_stats: GetMemoryStats,

    // Daemon context
    pub daemon_heartbeat_loop: Option<Rc<dyn DaemonHeartbeat>>,
    pub daemon_registry: Option<Rc<TriggerRegistry>>,
    pub daemon_approval_queue: Option<Rc<ApprovalQueue>>,
    /// In insertion order.
    pub webhook_triggers: Option<Vec<(String, Rc<WebhookTrigger>)>>,
    pub webhook_secret: Option<String>,
    pub webhook_rate_limiter: Option<Rc<WebhookRateLimiter>>,
    /// Per-server limiter for POST /api/vaults/:id/search; absent in tests that skip it.
    pub vault_search_rate_limiter: Option<Rc<WebhookRateLimiter>>,
    pub dashboard_token: Option<String>,
    pub identity_manager: Option<Rc<std::cell::RefCell<IdentityStateManager>>>,
    pub capability_manifest: Option<String>,
    pub daemon_storage: Option<Rc<DaemonStorage>>,
    /// The RUNNING message/token limiter.
    pub rate_limiter: Option<Rc<RateLimiter>>,
    pub history_depth: f64,
    pub trigger_fire_retention_days: f64,
    pub startup_notices: Vec<String>,
    pub boot_report: Option<BootReport>,
    pub auto_updater: Option<Rc<dyn UpdateControl>>,
    /// What the in-process `strada daemon …` commands act on.
    pub daemon_cli_context: Option<Rc<DaemonContext>>,
    pub daemon_jobs: Rc<DaemonJobRegistry>,

    pub chain_resilience_config: Option<ChainResilienceConfig>,

    // Multi-agent and delegation
    pub agent_manager: Option<Rc<dyn DashboardAgentManager>>,
    pub agent_budget_tracker: Option<Rc<dyn DashboardAgentBudgetTracker>>,
    pub delegation_log: Option<Rc<dyn DashboardDelegationLog>>,
    pub delegation_manager: Option<Rc<dyn DashboardDelegationManager>>,

    // Consolidation and deployment
    pub consolidation_engine: Option<Rc<dyn DashboardConsolidationEngine>>,
    pub deployment_executor: Option<Rc<dyn DashboardDeploymentExecutor>>,
    pub readiness_checker: Option<Rc<dyn DashboardReadinessChecker>>,

    pub strada_deps: Option<StradaDepsStatus>,

    // Extended services
    pub tool_registry: Option<Rc<dyn DashboardToolRegistry>>,
    pub orchestrator_sessions: Option<Rc<dyn DashboardOrchestratorSessions>>,
    pub soul_loader: Option<Rc<dyn DashboardSoulLoader>>,
    pub config_snapshot: Option<Rc<dyn Fn() -> Object>>,

    // Provider and user profile
    pub provider_manager: Option<Rc<dyn DashboardProviderManager>>,
    pub llm_provider: Option<Rc<dyn IAIProvider>>,
    pub user_profile_store: Option<Rc<dyn DashboardUserProfileStore>>,
    pub embedding_status_provider: Option<Rc<dyn DashboardEmbeddingStatusProvider>>,
    pub task_manager: Option<Rc<dyn DashboardTaskManager>>,
    pub provider_router: Option<Rc<dyn DashboardProviderRouter>>,

    // Workspace
    pub workspace_bus: Option<sb_contracts::dashboard::workspace_bus::WorkspaceBus>,
    /// Owner list W10-08 (server-types.ts line 501): read only by the monitor REST reads.
    pub monitor_activity_log: Rc<MonitorActivityLog>,
    pub canvas_storage: Option<Rc<CanvasStorage>>,
    pub project_root: Option<String>,

    pub skill_manager: Option<Rc<dyn DashboardSkillManager>>,

    pub vault_registry: Option<VaultRegistry>,
    /// Only set when bootstrap has primed the vault subsystem.
    pub vault_factory: Option<Rc<dyn VaultFactory>>,

    pub unified_budget_manager: Option<Rc<UnifiedBudgetManager>>,
    /// Owner list W10-12 (server-types.ts lines 52, 516): the vault and budget updates.
    pub ws_server: Option<Rc<dyn WsBroadcaster>>,

    // Rate limiting state, the server's own
    pub last_model_refresh_ms: Rc<std::cell::Cell<f64>>,
    pub last_update_check_ms: Rc<std::cell::Cell<f64>>,

    pub get_autonomous_defaults: Rc<dyn Fn() -> (bool, f64)>,

    /// `process.env`, as `sb_app` builds it.
    pub env: Rc<sb_log::runtime_paths::Env>,

    /// What the skill and change review modules reach the machine through. The server is
    /// built with it; `None` only where a test leaves those routes out.
    pub machine: Option<Machine>,
}

/// An object of a body, members in the order given.
pub(crate) fn object<const N: usize>(members: [(&str, Value); N]) -> Value {
    let mut out = Object::new();
    for (key, value) in members {
        out.insert(key, value);
    }
    Value::Object(out)
}

/// `res.writeHead(status, headers); res.end(JSON.stringify(data))`.
pub(crate) fn answer(
    res: &Response,
    status: u16,
    headers: &[(&str, &str)],
    data: &Value,
) -> Result<(), InvalidHeader> {
    let headers: Vec<(String, String)> = headers
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    res.write_head(status, &headers)?;
    // Bodies are made of parsed or plain values; only unbounded nesting could fail.
    res.end(json::stringify(data).unwrap_or_default().as_bytes());
    Ok(())
}

const JSON_HEADERS: [(&str, &str); 1] = [("Content-Type", "application/json")];

/// Send a JSON success response.
pub fn send_json(res: &Response, data: &Value, status: u16) {
    // A constant header cannot be refused.
    let _ = answer(res, status, &JSON_HEADERS, data);
}

/// Send a JSON error response.
pub fn send_json_error(res: &Response, status: u16, error: &str) {
    send_json(res, &object([("error", error.into())]), status);
}

/// `req.headers`, as the instance authorization reads them.
pub fn incoming_headers(req: &Request) -> IncomingHttpHeaders {
    let mut out = IncomingHttpHeaders::new();
    for (name, _) in &req.headers {
        if !out.contains_key(name)
            && let Some(value) = req.header(name)
        {
            out.insert(name.clone(), HeaderValue::One(value));
        }
    }
    out
}

/// `new URL(url, "http://localhost").searchParams` of a request target that begins with `/`
/// and one segment.
pub(crate) fn search_params(url: &str) -> sb_js::uri::SearchParams {
    let url = url.split_once('#').map_or(url, |(before, _)| before);
    let query = url.split_once('?').map_or("", |(_, query)| query);
    // `SearchParams::parse` drops one leading `?`, which the URL has already dropped.
    sb_js::uri::SearchParams::parse(&format!("?{query}"))
}
