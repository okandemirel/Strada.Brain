//! `dashboard/server.ts`: the dashboard's HTTP server.
//!
//! `GET /` is the status page, `GET /health` liveness, `GET /ready` readiness, and the rest
//! is the portal's REST API under `/api/`.

mod assets;
mod config_redaction;
mod health;
mod operator_credential;
mod router;
mod security_pipeline;
mod services;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_config::config::bind_host::resolve_bind_host;
use sb_config::config::config::ConfigError;
use sb_daemon::daemon::triggers::webhook_trigger::WebhookRateLimiter;
use sb_log::runtime_paths::Env;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_security::security::host_validation::resolve_allowed_hosts;

use super::daemon_jobs::DaemonJobRegistry;
use super::listener::Slot;
use super::monitor_routes::MonitorActivityLog;
use super::server_types::Machine;
use super::websocket_server::WebSocketDashboardServer;

pub use assets::{DASHBOARD_HTML, DASHBOARD_SCRIPT, SCRIPT_HASH};
pub use config_redaction::{
    mask_config_value, mask_every_value, mask_secret, mask_sensitive_config,
};
pub use router::StartError;
pub(super) use router::answer_dispatch_failure;
pub use services::{
    AgentServices, ConsolidationServices, CoreServices, DaemonWiring, ExtendedServices,
};

/// Vault search is embedding-backed and comparatively expensive: bursts are capped per
/// source address.
const VAULT_SEARCH_RATE_LIMIT_MAX: f64 = 30.0;
const VAULT_SEARCH_RATE_LIMIT_WINDOW_MS: f64 = 10_000.0;

/// What the server is constructed with.
pub struct DashboardServerOptions {
    pub port: u16,
    pub metrics: Rc<MetricsCollector>,
    /// Total entries, and whether there is an analysis cache.
    pub get_memory_stats: Rc<dyn Fn() -> Option<(f64, bool)>>,
    /// Loopback ports besides `port` whose pages the same-origin gate trusts.
    pub trusted_browser_ports: Vec<f64>,
    /// `BIND_HOST`'s, loopback by default, when absent.
    pub bind_host: Option<String>,
    /// `HTTP_ALLOWED_HOSTS`'s when absent.
    pub allowed_hosts: Option<Vec<String>>,
    /// Where to publish the local operator credential while listening; `None` publishes
    /// none, and then no request is ever the local operator.
    pub operator_credential_file: Option<String>,
    /// `WEBSOCKET_DASHBOARD_AUTH_TOKEN`; empty is none.
    pub dashboard_token: Option<String>,
    /// `process.env`.
    pub env: Rc<Env>,
    /// What the skill and change review modules reach the machine through.
    pub machine: Machine,
}

struct Inner {
    port: u16,
    bind_host: String,
    trusted_browser_ports: Vec<f64>,
    allowed_hosts: Vec<String>,
    metrics: Rc<MetricsCollector>,
    get_memory_stats: Rc<dyn Fn() -> Option<(f64, bool)>>,
    dashboard_token: Option<String>,
    operator_credential_file: Option<String>,
    /// Set only once its file is written. Never logged, never served.
    operator_token: RefCell<Option<String>>,
    /// The exact bytes written, so `stop` removes this run's file and no other.
    operator_credential_bytes: RefCell<Option<String>>,
    env: Rc<Env>,
    machine: Machine,
    services: RefCell<services::Services>,
    slot: Slot,
    daemon_jobs: Rc<DaemonJobRegistry>,
    vault_search_rate_limiter: Rc<WebhookRateLimiter>,
    monitor_activity_log: Rc<MonitorActivityLog>,
    ws_server: RefCell<Option<WebSocketDashboardServer>>,
    vault_ws_unsubscribe: RefCell<Option<Box<dyn Fn()>>>,
    last_model_refresh_ms: Rc<Cell<f64>>,
    last_update_check_ms: Rc<Cell<f64>>,
}

/// Clones are the same server.
#[derive(Clone)]
pub struct DashboardServer(Rc<Inner>);

impl DashboardServer {
    pub fn new(options: DashboardServerOptions) -> Result<Self, ConfigError> {
        let bind_host = match options.bind_host {
            Some(host) => host,
            None => resolve_bind_host(&options.env)?,
        };
        let env = options.env;
        let allowed_hosts = options
            .allowed_hosts
            .unwrap_or_else(|| resolve_allowed_hosts(|name| env.get(name).cloned()));
        Ok(DashboardServer(Rc::new(Inner {
            port: options.port,
            bind_host,
            trusted_browser_ports: options.trusted_browser_ports,
            allowed_hosts,
            metrics: options.metrics,
            get_memory_stats: options.get_memory_stats,
            dashboard_token: options.dashboard_token.filter(|t| !t.is_empty()),
            operator_credential_file: options.operator_credential_file,
            operator_token: RefCell::default(),
            operator_credential_bytes: RefCell::default(),
            env,
            machine: options.machine,
            services: RefCell::default(),
            slot: Slot::default(),
            daemon_jobs: Rc::default(),
            vault_search_rate_limiter: Rc::new(WebhookRateLimiter::new(
                VAULT_SEARCH_RATE_LIMIT_MAX,
                VAULT_SEARCH_RATE_LIMIT_WINDOW_MS,
            )),
            monitor_activity_log: Rc::default(),
            ws_server: RefCell::default(),
            vault_ws_unsubscribe: RefCell::default(),
            last_model_refresh_ms: Rc::default(),
            last_update_check_ms: Rc::default(),
        })))
    }

    /// The address the server is bound to, while it listens.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn test_bound_address(&self) -> Option<std::net::IpAddr> {
        self.0.slot.server().map(|server| server.address())
    }

    /// The bound port while listening, else the configured one.
    pub fn port(&self) -> u16 {
        self.bound_port()
    }
}
