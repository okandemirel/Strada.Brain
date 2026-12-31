//! What the workspace, history and bridge tests share.

#![allow(dead_code)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_js::json::{self, Value};
use sb_rt::{Bus, BusListener, Handled};
use sb_web::channels::web::transport::http::{Exchange, Server};
use sb_web::dashboard::test_hooks::serve;
use sb_web::dashboard::workspace_event_json::payload_value;

use super::common::web::{Reply, http};

/// The status a handler's `false` is answered with here.
pub const DECLINED: u16 = 599;

/// A server over one route handler.
pub fn route(handler: impl Fn(&Exchange) -> bool + 'static) -> Server {
    serve(Rc::new(move |exchange: Exchange| {
        if !handler(&exchange) {
            let _ = exchange.res.write_head(DECLINED, &[]);
            exchange.res.end(b"");
        }
    }))
    .unwrap()
}

pub async fn request(server: &Server, method: &str, url: &str, headers: &[(&str, &str)]) -> Reply {
    http(server.port(), method, url, headers, b"").await
}

pub fn parsed(reply: &Reply) -> Value {
    json::parse(&reply.text()).unwrap()
}

pub fn text_of(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

/// The logger the bridges and routes write to, once for the process.
pub fn logger() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let file = std::env::temp_dir().join(format!("w10-web2-ws-{}.log", std::process::id()));
        sb_log::create_logger("error", &file.to_string_lossy()).unwrap();
    });
}

pub fn workspace_bus() -> WorkspaceBus {
    Bus::new(|error| panic!("{}", error.message), sb_rt::date_now)
}

/// Every payload emitted under `names`, with its name, in order.
pub fn record(
    bus: &WorkspaceBus,
    names: &[&'static str],
) -> Rc<RefCell<Vec<(&'static str, Value)>>> {
    let seen: Rc<RefCell<Vec<(&'static str, Value)>>> = Rc::default();
    for &name in names {
        let sink = seen.clone();
        let listener: BusListener<WorkspaceEvent> = Rc::new(move |event: &WorkspaceEvent| {
            sink.borrow_mut().push((name, payload_value(event)));
            Handled::Done(Ok(()))
        });
        bus.on(name, &listener);
    }
    seen
}

/// The payloads recorded under one name.
pub fn under(seen: &Rc<RefCell<Vec<(&'static str, Value)>>>, name: &str) -> Vec<Value> {
    seen.borrow()
        .iter()
        .filter(|(n, _)| *n == name)
        .map(|(_, value)| value.clone())
        .collect()
}

/// A `RouteContext` with nothing wired.
pub fn route_context() -> sb_web::dashboard::server_types::RouteContext {
    sb_web::dashboard::server_types::RouteContext {
        memory_manager: None,
        channel: None,
        metrics_storage: None,
        learning_storage: None,
        runtime_artifact_manager: None,
        project_scope_fingerprint: None,
        goal_storage: None,
        metrics: Rc::new(sb_records::dashboard::metrics::MetricsCollector::new()),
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
        monitor_activity_log: Rc::default(),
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
