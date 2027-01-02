//! What the vault route tests share: the routes on a loopback server, and the doubles of the
//! factory and the context. The vaults themselves are `sb_testkit`'s.

#![allow(dead_code, clippy::unwrap_used, clippy::disallowed_methods)]

pub mod query;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::vault::vault_interface::IVault;
use sb_contracts::{AppError, LocalFuture};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_testkit::test_helpers::{FakeVault, create_fake_vault};
use sb_web::channels::web::transport::http::{Exchange, Request, Server};
use sb_web::dashboard::monitor_routes::reads::MonitorActivityLog;
use sb_web::dashboard::server_types::RouteContext;
use sb_web::dashboard::server_vault_routes::{VaultFactory, handle_vault_routes};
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

pub fn with_registry(registry: &VaultRegistry) -> RouteContext {
    let mut ctx = context();
    ctx.vault_registry = Some(registry.clone());
    ctx
}

pub fn fake_vault(id: &str) -> FakeVault {
    let mut vault = create_fake_vault();
    id.clone_into(&mut vault.id);
    vault
}

/// The vault routes on a loopback port.
pub struct Routes {
    pub port: u16,
    _server: Server,
}

/// What a request was answered with. `handled` is what the handler returned.
pub struct Answer {
    pub handled: bool,
    pub status: u16,
    pub text: String,
}

impl Answer {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap()
    }
}

/// The status a request the handler did not take is answered with, by this server.
const UNHANDLED: u16 = 299;

impl Routes {
    /// `x-test-source` stands for another source address.
    pub fn new(ctx: RouteContext) -> Self {
        let ctx = Rc::new(ctx);
        let server = serve(Rc::new(move |mut exchange: Exchange| {
            if let Some(source) = exchange.req.header("x-test-source") {
                let mut req: Request = (*exchange.req).clone();
                req.remote_address = Some(source);
                exchange.req = Rc::new(req);
            }
            let (url, method) = (exchange.req.url.clone(), exchange.req.method.clone());
            match handle_vault_routes(&url, &method, &exchange, &ctx) {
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
        send(self.port, method, path, headers, body).await
    }

    pub async fn get(&self, path: &str) -> Answer {
        self.send("GET", path, &[], "").await
    }

    pub async fn post(&self, path: &str, body: &Value) -> Answer {
        self.send("POST", path, &[], &body.to_string()).await
    }
}

pub async fn send(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Answer {
    let reply = http(port, method, path, headers, body.as_bytes()).await;
    Answer {
        handled: reply.status != UNHANDLED,
        status: reply.status,
        text: String::from_utf8_lossy(&reply.body).into_owned(),
    }
}

type Make = dyn Fn(String, String) -> LocalFuture<'static, Result<Rc<dyn IVault>, AppError>>;

/// A `VaultFactory` that records what it is asked for.
pub struct Factory {
    pub calls: RefCell<Vec<(String, String, &'static str)>>,
    make: Box<Make>,
}

impl Factory {
    pub fn new(
        make: impl Fn(String, String) -> LocalFuture<'static, Result<Rc<dyn IVault>, AppError>>
        + 'static,
    ) -> Rc<Self> {
        Rc::new(Factory {
            calls: RefCell::default(),
            make: Box::new(make),
        })
    }

    /// Gives a fake vault of the id and root asked for, at once.
    pub fn fakes() -> Rc<Self> {
        Self::new(|id, root| {
            let mut vault = fake_vault(&id);
            vault.root_path = root;
            Box::pin(std::future::ready(Ok(Rc::new(vault) as Rc<dyn IVault>)))
        })
    }
}

impl VaultFactory for Factory {
    fn create(
        &self,
        id: String,
        root_path: String,
        kind: &'static str,
    ) -> LocalFuture<'static, Result<Rc<dyn IVault>, AppError>> {
        self.calls
            .borrow_mut()
            .push((id.clone(), root_path.clone(), kind));
        (self.make)(id, root_path)
    }

    fn watch_debounce_ms(&self) -> Option<f64> {
        Some(800.0)
    }
}

/// Waits for a state, up to a minute.
pub async fn until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..12_000 {
        if done() {
            return;
        }
        sb_rt::sleep(5.0).await;
    }
    panic!("never happened: {what}");
}
