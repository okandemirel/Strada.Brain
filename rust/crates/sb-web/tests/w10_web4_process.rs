//! What the recording holds of the process: the start of both servers on a busy or impossible
//! port, the bare-name split, and on Linux the `process_*` series of the exporter. macOS has
//! other series of its own, which the recording (made on Linux) does not hold.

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
    WebSocketDashboardServer, WebSocketDashboardServerOptions, split_allowed_origins,
};
use serde_json::Value;

fn exporter(port: f64) -> PrometheusMetrics {
    PrometheusMetrics::new(
        PrometheusOptions {
            port,
            metrics: Rc::new(MetricsCollector::new()),
            get_memory_stats: Rc::new(|| Ok(None)),
            get_plugins_stats: None,
            bind_host: Some("127.0.0.1".into()),
            allowed_hosts: None,
        },
        &Default::default(),
    )
    .unwrap()
}

fn dashboard(port: f64) -> WebSocketDashboardServer {
    WebSocketDashboardServer::new(
        WebSocketDashboardServerOptions {
            port,
            bind_host: Some("127.0.0.1".into()),
            auth_token: None,
            metrics: Rc::new(MetricsCollector::new()),
            get_memory_stats: Rc::new(|| Ok(None)),
            get_plugins_stats: None,
            allowed_origins: None,
            allowed_hosts: None,
            max_auth_attempts: None,
            auth_lockout_ms: None,
        },
        &Default::default(),
    )
    .unwrap()
}

/// What escaped to `uncaughtException`, and the run's result.
fn run<T: Clone + 'static>(main: impl Future<Output = T> + 'static) -> (T, Vec<String>) {
    let uncaught: Rc<RefCell<Vec<String>>> = Rc::default();
    let seen = uncaught.clone();
    let hooks = sb_rt::Hooks {
        uncaught: Box::new(move |thrown| seen.borrow_mut().push(thrown.0.to_string())),
        ..Default::default()
    };
    let value = sb_rt::run_with(hooks, main).unwrap();
    let uncaught = uncaught.borrow().clone();
    (value, uncaught)
}

fn expected(name: &str, port: u16) -> Value {
    let text = support::fixture()["startFailures"][name].to_string();
    serde_json::from_str(&text.replace("{port}", &port.to_string())).unwrap()
}

#[test]
fn a_busy_port_rejects_the_exporter() {
    let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = held.local_addr().unwrap().port();
    let (settled, uncaught) = run(async move {
        let started = exporter(f64::from(port)).start().await;
        started.err().map(|e| e.to_string())
    });
    let want = expected("exporter busy", port);
    assert_eq!(settled.as_deref(), want["settled"].as_str());
    assert!(uncaught.is_empty(), "{uncaught:?}");
}

#[test]
fn a_busy_port_is_uncaught_by_the_dashboard_whose_start_never_settles() {
    let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = held.local_addr().unwrap().port();
    let (settled, uncaught) = run(async move {
        let server = dashboard(f64::from(port));
        let starting = sb_rt::start(async move { server.start().await.is_ok() });
        sb_rt::sleep(50.0).await;
        starting.is_settled()
    });
    let want = expected("dashboard busy", port);
    assert_eq!(want["settled"], "pending");
    assert!(!settled);
    assert_eq!(serde_json::json!(uncaught), want["uncaught"]);
}

#[test]
fn a_port_out_of_range_rejects_both() {
    let (settled, uncaught) = run(async {
        let exporter = exporter(70_000.0).start().await.err().unwrap().to_string();
        let dashboard = dashboard(70_000.0).start().await.err().unwrap().to_string();
        (exporter, dashboard)
    });
    assert_eq!(settled.0, expected("exporter out of range", 0)["settled"]);
    assert_eq!(settled.1, expected("dashboard out of range", 0)["settled"]);
    assert!(uncaught.is_empty(), "{uncaught:?}");
}

#[test]
fn the_origin_lists_split_as_the_originals() {
    for case in support::fixture()["split"].as_array().unwrap() {
        let entries: Vec<String> = serde_json::from_value(case[0].clone()).unwrap();
        let split = split_allowed_origins(&entries);
        let actual = serde_json::json!({
            "trustedOrigins": split.trusted_origins,
            "allowedHosts": split.allowed_hosts,
            "ignoredLoopback": split.ignored_loopback,
        });
        assert_eq!(actual, case[1], "{entries:?}");
    }
}

/// Each `process_*` block with its sample values masked.
#[cfg(target_os = "linux")]
fn process_blocks(text: &str) -> Vec<String> {
    let blocks = text.split("\n\n");
    blocks
        .filter(|block| block.starts_with("# HELP process_"))
        .map(|block| {
            let lines = block
                .trim_end()
                .split('\n')
                .map(|line| match line.starts_with('#') {
                    true => line.to_owned(),
                    false => format!("{} V", line.split(' ').next().unwrap()),
                });
            lines.collect::<Vec<_>>().join("\n")
        })
        .collect()
}

#[cfg(target_os = "linux")]
#[test]
fn the_process_series_are_the_originals_on_linux() {
    let fixture = support::fixture();
    let results = fixture["exporters"][0]["results"].as_array().unwrap();
    let original = results.iter().find_map(|r| r["text"].as_str()).unwrap();
    let (port, _) = run(async {
        let exporter = exporter(0.0);
        exporter.get_metrics().await.unwrap()
    });
    assert_eq!(process_blocks(&port), process_blocks(original));
}

/// The order of the whole text, which the replay and the case above each see a part of.
#[cfg(target_os = "linux")]
#[test]
fn the_series_stand_in_the_originals_order_on_linux() {
    let names = |text: &str| -> Vec<String> {
        let types = text.lines().filter_map(|line| line.strip_prefix("# TYPE "));
        types
            .map(|rest| rest.split(' ').next().unwrap().to_owned())
            .collect()
    };
    let fixture = support::fixture();
    let results = fixture["exporters"][0]["results"].as_array().unwrap();
    let mut original = names(results.iter().find_map(|r| r["text"].as_str()).unwrap());
    original.retain(|name| !support::metrics_text::NODE.contains(&name.as_str()));
    let (port, _) = run(async {
        // The plugin count stands with the getter the recording's first run has.
        let exporter = exporter(0.0);
        exporter.get_metrics().await.unwrap()
    });
    assert_eq!(names(&port), original);
}
