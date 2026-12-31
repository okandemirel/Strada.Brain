//! The calls of `held-out.json`'s `lifecycles`, made on both servers without waiting for one
//! another: what settles, in which order, and what is logged or escapes.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
#[path = "w10_web4_support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_records::dashboard::metrics::MetricsCollector;
use sb_web::dashboard::prometheus::{PrometheusMetrics, PrometheusOptions};
use sb_web::dashboard::websocket_server::{
    WebSocketDashboardServer, WebSocketDashboardServerOptions,
};
use serde_json::{Value, json};

/// Either server, for the calls both have.
#[derive(Clone)]
enum Server {
    Exporter(PrometheusMetrics),
    Dashboard(WebSocketDashboardServer),
}

impl Server {
    fn new(kind: &str, port: f64) -> Self {
        let metrics = Rc::new(MetricsCollector::new());
        let bind_host = Some("127.0.0.1".into());
        let env = Default::default();
        if kind == "exporter" {
            let options = PrometheusOptions {
                port,
                metrics,
                get_memory_stats: Rc::new(|| Ok(None)),
                get_plugins_stats: None,
                bind_host,
                allowed_hosts: Some(Vec::new()),
            };
            return Self::Exporter(PrometheusMetrics::new(options, &env).unwrap());
        }
        let options = WebSocketDashboardServerOptions {
            port,
            bind_host,
            auth_token: None,
            metrics,
            get_memory_stats: Rc::new(|| Ok(None)),
            get_plugins_stats: None,
            allowed_origins: None,
            allowed_hosts: Some(Vec::new()),
            max_auth_attempts: None,
            auth_lockout_ms: None,
        };
        Self::Dashboard(WebSocketDashboardServer::new(options, &env).unwrap())
    }

    /// What the call settles with: nothing, or the message it rejects with.
    async fn call(&self, name: &str) -> Option<String> {
        match (self, name) {
            (Self::Exporter(s), "start") => s.start().await.err().map(|e| e.to_string()),
            (Self::Dashboard(s), "start") => s.start().await.err().map(|e| e.to_string()),
            (Self::Exporter(s), _) => {
                s.stop().await;
                None
            }
            (Self::Dashboard(s), _) => {
                s.stop().await;
                None
            }
        }
    }
}

/// `lifecycles()` of the recorder, one script of it.
async fn lifecycle(run: Value, busy: u16, log: support::log::Log) -> Value {
    let port = match run["port"].as_str() {
        Some("busy") => f64::from(busy),
        Some(other) => other.parse().unwrap(),
        None => run["port"].as_f64().unwrap(),
    };
    log.take();
    let server = Server::new(run["kind"].as_str().unwrap(), port);
    let settled: Rc<RefCell<Vec<String>>> = Rc::default();
    for (index, call) in run["script"].as_str().unwrap().split(' ').enumerate() {
        if call == "wait" {
            sb_rt::sleep(40.0).await;
            continue;
        }
        let (server, call, settled) = (server.clone(), call.to_owned(), settled.clone());
        drop(sb_rt::start(async move {
            let rejected = server.call(&call).await.map(|e| format!(": {e}"));
            let said = format!("{index} {call}{}", rejected.unwrap_or_default());
            settled.borrow_mut().push(said);
        }));
    }
    sb_rt::sleep(60.0).await;
    let settled = settled.borrow().clone();
    let got = json!({ "settled": settled, "logs": log.take() });
    server.call("stop").await;
    let shown = got.to_string().replace(&busy.to_string(), "{busy}");
    serde_json::from_str(&shown).unwrap()
}

#[test]
fn calls_that_are_not_waited_for_settle_as_the_originals_do() {
    let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = held.local_addr().unwrap().port();
    let log = support::log::Log::new();
    let mut failures = Vec::new();
    for run in support::recording("held-out.json")["lifecycles"]
        .as_array()
        .unwrap()
    {
        let hooks = sb_rt::Hooks {
            uncaught: Box::new(|thrown| {
                support::log::note(&json!(["uncaught", thrown.0.to_string()]));
            }),
            ..Default::default()
        };
        let main = lifecycle(run.clone(), busy, log.clone());
        let actual = sb_rt::run_with(hooks, main).unwrap();
        let expected = json!({ "settled": run["settled"], "logs": run["logs"] });
        let at = format!("{} {} {}", run["kind"], run["port"], run["script"]);
        failures.extend(support::differs(&at, &expected, &actual));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
