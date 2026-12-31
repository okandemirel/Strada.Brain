//! What the route tests of the dashboard server share: one route handler on a loopback server,
//! a context with nothing wired, and a pinned identity store.

#![allow(dead_code, clippy::unwrap_used, clippy::disallowed_methods)]

pub mod budget;

use std::rc::Rc;

use sb_contracts::AppError;
use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_extensions::skills::World;
use sb_extensions::skills::skill_registry_client::{FetchResponse, RegistryFetch};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_security::channels::web::instance_authorization::{
    InstanceIdentityStoreView, set_instance_identity_store,
};
use sb_web::channels::web::transport::http::{Exchange, Server};
use sb_web::dashboard::monitor_routes::reads::MonitorActivityLog;
use sb_web::dashboard::server_types::{Machine, RouteContext};
use sb_web::dashboard::test_hooks::serve;
use serde_json::Value;

use crate::common::web::http;

/// A context with nothing but what every server has.
pub fn context() -> RouteContext {
    RouteContext {
        memory_manager: None,
        channel: None,
        metrics_storage: None,
        learning_storage: None,
        runtime_artifact_manager: None,
        project_scope_fingerprint: None,
        goal_storage: None,
        metrics: Rc::new(MetricsCollector::new()),
        get_memory_stats: Rc::new(|| Ok(None)),
        daemon_heartbeat_loop: None,
        daemon_registry: None,
        daemon_approval_queue: None,
        webhook_triggers: None,
        webhook_secret: None,
        webhook_rate_limiter: None,
        vault_search_rate_limiter: None,
        dashboard_token: None,
        identity_manager: None,
        capability_manifest: None,
        daemon_storage: None,
        rate_limiter: None,
        history_depth: 0.0,
        trigger_fire_retention_days: 0.0,
        startup_notices: Vec::new(),
        boot_report: None,
        auto_updater: None,
        daemon_cli_context: None,
        daemon_jobs: Rc::new(sb_web::dashboard::daemon_jobs::DaemonJobRegistry::default()),
        chain_resilience_config: None,
        agent_manager: None,
        agent_budget_tracker: None,
        delegation_log: None,
        delegation_manager: None,
        consolidation_engine: None,
        deployment_executor: None,
        readiness_checker: None,
        strada_deps: None,
        tool_registry: None,
        orchestrator_sessions: None,
        soul_loader: None,
        config_snapshot: None,
        provider_manager: None,
        llm_provider: None,
        user_profile_store: None,
        embedding_status_provider: None,
        task_manager: None,
        provider_router: None,
        workspace_bus: None,
        monitor_activity_log: Rc::new(MonitorActivityLog::default()),
        canvas_storage: None,
        project_root: None,
        skill_manager: None,
        vault_registry: None,
        vault_factory: None,
        unified_budget_manager: None,
        ws_server: None,
        last_model_refresh_ms: Default::default(),
        last_update_check_ms: Default::default(),
        env: Default::default(),
        machine: None,
        get_autonomous_defaults: Rc::new(|| (false, 0.0)),
    }
}

/// An identity store that issued these ids; `token-<id>` is each one's token, and the first
/// is the owner. With none it is an instance nobody has an identity on.
pub struct Identities(pub Vec<&'static str>);

impl InstanceIdentityStoreView for Identities {
    fn verify(&self, profile_id: &str, profile_token: &str) -> Result<bool, AppError> {
        Ok(self.0.contains(&profile_id) && profile_token == format!("token-{profile_id}"))
    }
    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        Ok(self.0.first().map(|id| (*id).to_owned()))
    }
    fn has(&self, profile_id: &str) -> Result<bool, AppError> {
        Ok(self.0.contains(&profile_id))
    }
    fn count(&self) -> Result<f64, AppError> {
        Ok(self.0.len() as f64)
    }
}

/// Pins the identity store of this thread, so that the machine's database is never read.
pub fn pin_identities(ids: &[&'static str]) {
    set_instance_identity_store(Some(Rc::new(Identities(ids.to_vec()))));
}

pub type Handler = fn(&str, &str, &Exchange, &Rc<RouteContext>) -> Result<bool, AppError>;

/// The status a request the handler did not take is answered with, by this server.
const UNHANDLED: u16 = 299;

/// One route module on a loopback port.
pub struct Routes {
    pub port: u16,
    pub ctx: Rc<RouteContext>,
    _server: Server,
}

/// What a request was answered with. `handled` is what the handler returned.
pub struct Answer {
    pub handled: bool,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub text: String,
}

impl Answer {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_else(|e| panic!("{e}: {}", self.text))
    }
}

impl Routes {
    /// Pins an identity store nobody is in; [`pin_identities`] afterwards replaces it.
    pub fn new(handler: Handler, ctx: RouteContext) -> Self {
        pin_identities(&[]);
        let ctx = Rc::new(ctx);
        let given = ctx.clone();
        let server = serve(Rc::new(move |exchange: Exchange| {
            let (url, method) = (exchange.req.url.clone(), exchange.req.method.clone());
            match handler(&url, &method, &exchange, &given) {
                Ok(true) => {}
                Ok(false) => {
                    exchange.res.write_head(UNHANDLED, &[]).unwrap();
                    exchange.res.end(b"");
                }
                Err(error) => {
                    exchange.res.write_head(598, &[]).unwrap();
                    exchange.res.end(error.message.as_bytes());
                }
            }
        }))
        .unwrap();
        Routes {
            port: server.port(),
            ctx,
            _server: server,
        }
    }

    pub async fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Answer {
        let reply = http(self.port, method, path, headers, body.as_bytes()).await;
        Answer {
            handled: reply.status != UNHANDLED,
            status: reply.status,
            text: String::from_utf8_lossy(&reply.body).into_owned(),
            headers: reply.headers,
        }
    }

    pub async fn get(&self, path: &str) -> Answer {
        self.send("GET", path, &[], "").await
    }

    pub async fn post(&self, path: &str, body: &Value) -> Answer {
        self.send("POST", path, &[], &body.to_string()).await
    }
}

/// Runs a test's body on the runtime.
pub fn run(body: impl std::future::Future<Output = ()> + 'static) {
    sb_rt::run(body).unwrap();
}

/// The registry `fetch` of a test that must not reach the network.
pub struct NoRegistry;

impl RegistryFetch for NoRegistry {
    fn fetch(&self, url: &str, _: f64) -> sb_rt::Task<Result<FetchResponse, String>> {
        let message = format!("a test fetched {url}");
        sb_rt::start(async move { Err(message) })
    }
}

/// A machine whose home is `home` and whose `PATH` holds nothing, so that no real program is
/// ever started.
pub fn machine(home: &str) -> Machine {
    let entries = [
        ("HOME", home.to_owned()),
        ("STRADA_HOME", format!("{home}/strada")),
        ("PATH", format!("{home}/bin")),
    ];
    let env = ProcessEnv::from_entries(
        entries
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    );
    Machine {
        world: World {
            host: EnvHost::system(env.clone()),
            env,
            db: sb_sqlite::Db::spawn().unwrap(),
        },
        registry_fetch: Rc::new(NoRegistry),
    }
}
