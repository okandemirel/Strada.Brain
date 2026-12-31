//! The original's cases, under their names: `dashboard/prometheus.test.ts`,
//! `prometheus.request-guard.test.ts`, `websocket-server.test.ts`, `websocket-server.auth.test.ts`,
//! `websocket-server.origins.test.ts` and two cases of `core/bind-host.test.ts`.
//! `fixtures/sb-web/W10-WEB4/ported-tests.txt` says which are left and why.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
#[path = "w10_web4_support/mod.rs"]
mod support;

use std::cell::{Cell, RefCell};
use std::net::{IpAddr, Ipv4Addr};
use std::rc::Rc;

use sb_js::json::{self, Object, Value};
use sb_log::runtime_paths::Env;
use sb_records::dashboard::metrics::{MemoryStats, MetricsCollector};
use sb_web::dashboard::plugins_stats::PluginsStats;
use sb_web::dashboard::prometheus::{PrometheusMetrics, PrometheusOptions};
use sb_web::dashboard::websocket_server::{
    CommandHandler, WebSocketDashboardServer, WebSocketDashboardServerOptions,
    split_allowed_origins,
};
use support::client::{Client, exchange, frame, until};

fn run(main: impl Future<Output = ()> + 'static) {
    sb_rt::run(main).unwrap();
}

// ─── The exporter ────────────────────────────────────────────────────────────

struct Exporter {
    prometheus: PrometheusMetrics,
    metrics: Rc<MetricsCollector>,
}

fn exporter() -> Exporter {
    let metrics = Rc::new(MetricsCollector::new());
    let prometheus = PrometheusMetrics::new(
        PrometheusOptions {
            port: 0.0,
            metrics: metrics.clone(),
            get_memory_stats: Rc::new(|| {
                Ok(Some(MemoryStats {
                    total_entries: 100.0,
                    has_analysis_cache: true,
                }))
            }),
            get_plugins_stats: Some(Rc::new(|| {
                Some(PluginsStats {
                    loaded: 5.0,
                    directories: vec!["./plugins".into()],
                })
            })),
            bind_host: None,
            allowed_hosts: None,
        },
        &Env::default(),
    )
    .unwrap();
    Exporter {
        prometheus,
        metrics,
    }
}

impl Exporter {
    async fn started(&self) -> u16 {
        self.prometheus.start().await.unwrap();
        self.prometheus.test_port().unwrap()
    }

    async fn text(&self) -> String {
        self.prometheus.get_metrics().await.unwrap()
    }
}

/// The whole response to a `GET`: the head, then the chunked body as sent.
async fn get(port: u16, path: &str) -> String {
    let request =
        format!("GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n");
    exchange(port, &request).await
}

fn status(response: &str) -> &str {
    response.split(' ').nth(1).unwrap_or_default()
}

fn contains_all(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "no {part} in {text}");
    }
}

#[test]
fn should_start_and_stop_the_server() {
    run(async {
        let e = exporter();
        let response = get(e.started().await, "/health").await;
        assert_eq!(status(&response), "200");
        contains_all(
            &response,
            &[r#"{"status":"ok","prometheus":true,"metricsEndpoint":"/metrics"}"#],
        );
        e.prometheus.stop().await;
    });
}

#[test]
fn should_expose_metrics_endpoint() {
    run(async {
        let e = exporter();
        let response = get(e.started().await, "/metrics").await;
        assert_eq!(status(&response), "200");
        contains_all(
            &response,
            &[
                "Content-Type: text/plain",
                "strada_messages_total",
                "strada_tool_calls_total",
                "strada_tokens_total",
                "strada_active_sessions",
                "strada_memory_usage_bytes",
                "strada_plugins_loaded",
                "strada_request_duration_seconds",
                "strada_tool_duration_seconds",
                "strada_llm_latency_seconds",
                "process_cpu_seconds_total",
                "process_resident_memory_bytes",
            ],
        );
        e.prometheus.stop().await;
    });
}

#[test]
fn should_record_llm_latency() {
    run(async {
        let e = exporter();
        e.started().await;
        let p = &e.prometheus;
        p.record_llm_latency("claude", "claude-3-opus", 1500.0)
            .unwrap();
        p.record_llm_latency("claude", "claude-3-opus", 2000.0)
            .unwrap();
        p.record_llm_latency("openai", "gpt-4", 800.0).unwrap();
        contains_all(
            &e.text().await,
            &[
                "strada_llm_latency_seconds_bucket",
                r#"provider="claude",model="claude-3-opus""#,
                r#"provider="openai",model="gpt-4""#,
                "strada_llm_latency_seconds_count",
            ],
        );
        p.stop().await;
    });
}

#[test]
fn should_record_message_duration() {
    run(async {
        let e = exporter();
        e.started().await;
        let p = &e.prometheus;
        p.record_message_duration("success", 5000.0).unwrap();
        p.record_message_duration("success", 8000.0).unwrap();
        p.record_message_duration("error", 2000.0).unwrap();
        contains_all(
            &e.text().await,
            &[
                "strada_message_duration_seconds_bucket",
                r#"status="success""#,
                r#"status="error""#,
                "strada_message_duration_seconds_count",
            ],
        );
        p.stop().await;
    });
}

#[test]
fn should_record_request_duration() {
    run(async {
        let e = exporter();
        e.started().await;
        let p = &e.prometheus;
        p.record_request_duration("GET", 100.0).unwrap();
        p.record_request_duration("POST", 200.0).unwrap();
        contains_all(
            &e.text().await,
            &[
                "strada_request_duration_seconds_bucket",
                r#"method="GET""#,
                r#"method="POST""#,
            ],
        );
        p.stop().await;
    });
}

#[test]
fn should_update_dynamic_metrics() {
    run(async {
        let e = exporter();
        e.started().await;
        contains_all(
            &e.text().await,
            &[
                "strada_active_sessions",
                "strada_plugins_loaded 5",
                r#"strada_memory_usage_bytes{type="rss"}"#,
            ],
        );
        e.prometheus.stop().await;
    });
}

#[test]
fn should_serve_html_info_page_on_root_endpoint() {
    run(async {
        let e = exporter();
        let response = get(e.started().await, "/").await;
        assert_eq!(status(&response), "200");
        contains_all(
            &response,
            &[
                "Content-Type: text/html",
                "Strada Brain Prometheus Metrics",
                "/metrics",
                "strada_messages_total",
            ],
        );
        e.prometheus.stop().await;
    });
}

#[test]
fn should_return_404_for_unknown_endpoints() {
    run(async {
        let e = exporter();
        let response = get(e.started().await, "/unknown").await;
        assert_eq!(status(&response), "404");
        e.prometheus.stop().await;
    });
}

#[test]
fn exports_messages_recorded_on_the_collector_as_status_received() {
    run(async {
        let e = exporter();
        e.metrics.record_message();
        e.metrics.record_message();
        let text = e.text().await;
        contains_all(&text, &[r#"strada_messages_total{status="received"} 2"#]);
        assert!(!text.contains(r#"strada_messages_total{status="success"} 2"#));
    });
}

#[test]
fn exports_token_usage_recorded_on_the_collector() {
    run(async {
        let e = exporter();
        e.metrics.record_token_usage(100.0, 40.0, "openai");
        contains_all(
            &e.text().await,
            &[
                r#"strada_tokens_total{type="input"} 100"#,
                r#"strada_tokens_total{type="output"} 40"#,
                r#"strada_tokens_total{type="total"} 140"#,
            ],
        );
    });
}

fn call(metrics: &MetricsCollector, tool: &str, duration: f64, error: Option<&str>) {
    let message = error.map(sb_js::JsString::from);
    metrics
        .record_tool_call(tool, duration, error.is_none(), message.as_ref())
        .unwrap();
}

#[test]
fn exports_tool_calls_and_errors_recorded_on_the_collector() {
    run(async {
        let e = exporter();
        call(&e.metrics, "file_read", 5.0, None);
        call(&e.metrics, "file_read", 5.0, None);
        call(&e.metrics, "shell_exec", 5.0, Some("boom"));
        let text = e.text().await;
        contains_all(
            &text,
            &[
                r#"strada_tool_calls_total{tool="file_read",status="success"} 2"#,
                r#"strada_tool_calls_total{tool="shell_exec",status="error"} 1"#,
                r#"strada_tool_errors_total{tool="shell_exec"} 1"#,
            ],
        );
        assert!(!text.contains(r#"strada_tool_calls_total{tool="shell_exec",status="success"}"#));
    });
}

#[test]
fn splits_the_collectors_call_total_into_success_and_error_series() {
    run(async {
        let e = exporter();
        for _ in 0..70 {
            call(&e.metrics, "file_write", 5.0, None);
        }
        for _ in 0..30 {
            call(&e.metrics, "file_write", 5.0, Some("EACCES"));
        }
        let text = e.text().await;
        contains_all(
            &text,
            &[
                r#"strada_tool_calls_total{tool="file_write",status="success"} 70"#,
                r#"strada_tool_calls_total{tool="file_write",status="error"} 30"#,
                r#"strada_tool_errors_total{tool="file_write"} 30"#,
            ],
        );
        assert!(
            !text.contains(r#"strada_tool_calls_total{tool="file_write",status="success"} 100"#)
        );
        for _ in 0..5 {
            call(&e.metrics, "file_write", 5.0, Some("EACCES"));
        }
        contains_all(
            &e.text().await,
            &[
                r#"strada_tool_calls_total{tool="file_write",status="success"} 70"#,
                r#"strada_tool_calls_total{tool="file_write",status="error"} 35"#,
            ],
        );
    });
}

#[test]
fn advances_counters_by_the_delta() {
    run(async {
        let e = exporter();
        e.metrics.record_message();
        for _ in 0..3 {
            e.text().await;
        }
        contains_all(
            &e.text().await,
            &[r#"strada_messages_total{status="received"} 1"#],
        );
    });
}

#[test]
fn observes_tool_durations() {
    run(async {
        let e = exporter();
        call(&e.metrics, "file_read", 250.0, None);
        call(&e.metrics, "file_read", 750.0, None);
        contains_all(
            &e.text().await,
            &[
                r#"strada_tool_duration_seconds_count{tool="file_read"} 2"#,
                "strada_tool_duration_seconds_sum{tool=\"file_read\"} 1\n",
            ],
        );
    });
}

#[test]
fn keeps_counting_after_more_activity_between_scrapes() {
    run(async {
        let e = exporter();
        e.metrics.record_message();
        e.text().await;
        e.metrics.record_message();
        e.metrics.record_message();
        contains_all(
            &e.text().await,
            &[r#"strada_messages_total{status="received"} 3"#],
        );
    });
}

/// The port's registry renders without failing; what can fail a scrape is `getMemoryStats`.
#[test]
fn answers_500_when_serializing_the_registry_fails_and_keeps_serving() {
    run(async {
        let failed = Cell::new(false);
        let prometheus = PrometheusMetrics::new(
            PrometheusOptions {
                port: 0.0,
                metrics: Rc::new(MetricsCollector::new()),
                get_memory_stats: Rc::new(move || match failed.replace(true) {
                    false => Err("collector threw".into()),
                    true => Ok(None),
                }),
                get_plugins_stats: None,
                bind_host: Some("127.0.0.1".into()),
                allowed_hosts: None,
            },
            &Env::default(),
        )
        .unwrap();
        prometheus.start().await.unwrap();
        let port = prometheus.test_port().unwrap();
        // An unhandled rejection panics the run.
        assert_eq!(status(&get(port, "/metrics").await), "500");
        assert_eq!(status(&get(port, "/metrics").await), "200");
        prometheus.stop().await;
    });
}

// ─── The WebSocket dashboard ─────────────────────────────────────────────────

struct Options {
    auth_token: Option<&'static str>,
    allowed_origins: Option<&'static [&'static str]>,
    bind_host: Option<&'static str>,
}

const DEFAULTS: Options = Options {
    auth_token: None,
    allowed_origins: None,
    bind_host: None,
};

fn dashboard(options: Options) -> WebSocketDashboardServer {
    WebSocketDashboardServer::new(
        WebSocketDashboardServerOptions {
            port: 0.0,
            bind_host: options.bind_host.map(str::to_owned),
            auth_token: options.auth_token.map(str::to_owned),
            metrics: Rc::new(MetricsCollector::new()),
            get_memory_stats: Rc::new(|| Ok(None)),
            get_plugins_stats: None,
            allowed_origins: options
                .allowed_origins
                .map(|list| list.iter().map(|o| (*o).to_owned()).collect()),
            allowed_hosts: None,
            max_auth_attempts: None,
            auth_lockout_ms: None,
        },
        &Env::default(),
    )
    .unwrap()
}

async fn started(options: Options) -> (WebSocketDashboardServer, u16) {
    let server = dashboard(options);
    server.start().await.unwrap();
    let port = server.test_port();
    (server, port)
}

fn secret() -> Options {
    Options {
        auth_token: Some("secret-token"),
        ..DEFAULTS
    }
}

async fn handshake(port: u16, origin: Option<String>) -> Client {
    let client = Client::connect(port);
    let origin = origin
        .map(|o| format!("Origin: {o}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "GET /ws HTTP/1.1\r\nHost: localhost:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n{origin}\r\n"
    );
    client.write(request.as_bytes()).await;
    until("the handshake", || {
        let s = client.state.borrow();
        s.ended || (s.upgraded && s.got.len() >= 2)
    })
    .await;
    client
}

fn accepted(client: &Client) -> bool {
    client.state.borrow().upgraded
}

/// The text messages of `kind` a client has had.
fn messages(client: &Client, kind: &str) -> Vec<serde_json::Value> {
    let state = client.state.borrow();
    let texts = state.got.iter().filter_map(|g| g.strip_prefix("text:"));
    texts
        .map(|t| serde_json::from_str::<serde_json::Value>(t).unwrap())
        .filter(|m| m["type"] == kind)
        .collect()
}

async fn wait_for(client: &Client, kind: &str, count: usize) -> serde_json::Value {
    until(kind, || messages(client, kind).len() >= count).await;
    messages(client, kind)[count - 1].clone()
}

async fn send(client: &Client, message: &str) {
    client.write(&frame(0x81, message.as_bytes())).await;
}

async fn auth(client: &Client, token: &str) {
    send(
        client,
        &format!(r#"{{"type":"auth","payload":{{"token":"{token}"}}}}"#),
    )
    .await;
}

async fn page(port: u16) -> String {
    let response = get(port, "/").await;
    assert_eq!(status(&response), "200");
    response
}

fn bootstrap<'a>(page: &'a str, name: &str) -> &'a str {
    let key = format!("const BOOTSTRAP_{name} = ");
    let from = page.find(&key).unwrap() + key.len();
    let line = &page[from..from + page[from..].find('\n').unwrap()];
    line.trim_end().trim_end_matches(';')
}

fn handler(answer: fn() -> Value, calls: Rc<RefCell<Vec<(String, String)>>>) -> CommandHandler {
    Rc::new(move |command: &str, data: Option<Value>| {
        let data = data
            .map(|d| json::stringify(&d).unwrap())
            .unwrap_or_default();
        calls.borrow_mut().push((command.to_owned(), data));
        let task = sb_rt::Task::pending();
        task.settle(Ok(Some(answer())));
        Ok(task)
    })
}

fn nothing() -> CommandHandler {
    handler(|| Value::Null, Rc::default())
}

#[test]
fn ws_should_start_and_stop_the_server() {
    run(async {
        let (server, _) = started(DEFAULTS).await;
        assert_eq!(server.get_client_count(), 0);
        server.stop().await;
    });
}

#[test]
fn should_accept_websocket_connections() {
    run(async {
        let (server, port) = started(DEFAULTS).await;
        assert!(accepted(&handshake(port, None).await));
        assert_eq!(server.get_client_count(), 1);
        server.stop().await;
    });
}

#[test]
fn should_handle_authentication_when_token_is_required() {
    run(async {
        let (server, port) = started(secret()).await;
        let client = handshake(port, None).await;
        assert_eq!(
            wait_for(&client, "auth", 1).await["payload"]["requiresAuth"],
            true
        );
        auth(&client, "wrong-token").await;
        wait_for(&client, "auth_error", 1).await;
        auth(&client, "secret-token").await;
        wait_for(&client, "auth_success", 1).await;
        server.stop().await;
    });
}

#[test]
fn should_handle_commands() {
    run(async {
        let (server, port) = started(secret()).await;
        let calls: Rc<RefCell<Vec<(String, String)>>> = Rc::default();
        let answer = || {
            let mut result = Object::new();
            result.insert("result", "success");
            Value::Object(result)
        };
        server.register_command_handler("test_command", handler(answer, calls.clone()));
        assert_eq!(bootstrap(&page(port).await, "AUTH_TOKEN"), "null");
        let client = handshake(port, None).await;
        auth(&client, "secret-token").await;
        wait_for(&client, "auth_success", 1).await;
        send(
            &client,
            r#"{"type":"command","id":"cmd-1","payload":{"command":"test_command","data":{"foo":"bar"}}}"#,
        )
        .await;
        let result = wait_for(&client, "command_result", 1).await;
        assert_eq!(
            *calls.borrow(),
            [("test_command".to_owned(), r#"{"foo":"bar"}"#.to_owned())]
        );
        assert_eq!(result["id"], "cmd-1");
        assert_eq!(result["payload"]["command"], "test_command");
        assert_eq!(result["payload"]["success"], true);
        assert_eq!(result["payload"]["result"]["result"], "success");
        server.stop().await;
    });
}

#[test]
fn should_broadcast_messages_to_all_clients() {
    run(async {
        let (server, port) = started(DEFAULTS).await;
        let clients = [handshake(port, None).await, handshake(port, None).await];
        let mut payload = Object::new();
        payload.insert("message", "Test broadcast");
        let mut message = Object::new();
        message.insert("type", "notification");
        message.insert("payload", Value::Object(payload));
        server.broadcast(message);
        for client in &clients {
            let got = wait_for(client, "notification", 1).await;
            assert_eq!(got["payload"]["message"], "Test broadcast");
        }
        server.stop().await;
    });
}

#[test]
fn should_handle_ping_pong() {
    run(async {
        let (server, port) = started(DEFAULTS).await;
        let client = handshake(port, None).await;
        send(&client, r#"{"type":"ping"}"#).await;
        wait_for(&client, "pong", 1).await;
        server.stop().await;
    });
}

#[test]
fn should_serve_html_dashboard_on_http_endpoint() {
    run(async {
        let (server, port) = started(DEFAULTS).await;
        let response = page(port).await;
        contains_all(
            &response,
            &[
                "Content-Type: text/html",
                "Strada Brain WebSocket Dashboard",
            ],
        );
        server.stop().await;
    });
}

#[test]
fn should_serve_health_check_endpoint() {
    run(async {
        let (server, port) = started(DEFAULTS).await;
        let response = get(port, "/health").await;
        assert_eq!(status(&response), "200");
        contains_all(
            &response,
            &[r#"{"status":"ok","websocket":true,"clients":0}"#],
        );
        server.stop().await;
    });
}

#[test]
fn should_track_read_only_clients_as_authenticated_when_command_auth_is_disabled() {
    run(async {
        let (server, port) = started(DEFAULTS).await;
        assert_eq!(bootstrap(&page(port).await, "AUTH_TOKEN"), "null");
        let client = handshake(port, None).await;
        wait_for(&client, "auth", 1).await;
        assert_eq!(server.get_authenticated_client_count(), 1);
        server.stop().await;
    });
}

#[test]
fn runs_read_only_when_no_static_token_is_configured() {
    run(async {
        let (server, port) = started(DEFAULTS).await;
        let client = handshake(port, None).await;
        let payload = wait_for(&client, "auth", 1).await["payload"].clone();
        assert_eq!(payload["requiresAuth"], false);
        assert_eq!(payload["readOnly"], true);
        assert_eq!(payload["commandMode"], false);
        server.stop().await;
    });
}

#[test]
fn does_not_bootstrap_a_generated_auth_token_into_the_embedded_dashboard_page() {
    run(async {
        let (server, port) = started(DEFAULTS).await;
        assert_eq!(bootstrap(&page(port).await, "AUTH_TOKEN"), "null");
        server.stop().await;
    });
}

#[test]
fn does_not_embed_configured_auth_tokens_into_the_dashboard_page() {
    run(async {
        let (server, port) = started(secret()).await;
        let html = page(port).await;
        assert_eq!(bootstrap(&html, "AUTH_TOKEN"), "null");
        assert!(!html.contains("secret-token"));
        server.stop().await;
    });
}

/// Whether a handshake with `origin(port)` is accepted by a server with `allowed_origins`.
async fn origin_is_accepted(
    allowed_origins: Option<&'static [&'static str]>,
    origin: Option<fn(u32) -> String>,
) -> bool {
    let (server, port) = started(Options {
        allowed_origins,
        ..DEFAULTS
    })
    .await;
    let client = handshake(port, origin.map(|o| o(u32::from(port)))).await;
    let outcome = accepted(&client);
    server.stop().await;
    outcome
}

macro_rules! origin_case {
    ($name:ident, $allowed:expr, $origin:expr, $accepted:expr) => {
        #[test]
        fn $name() {
            run(async {
                assert_eq!(origin_is_accepted($allowed, $origin).await, $accepted);
            });
        }
    };
}

origin_case!(
    rejects_connections_with_non_localhost_origin,
    None,
    Some(|_| "http://evil.com".into()),
    false
);
origin_case!(
    allows_connections_from_its_own_localhost_origin,
    None,
    Some(|p| format!("http://localhost:{p}")),
    true
);
origin_case!(
    allows_connections_from_its_own_127_0_0_1_origin,
    None,
    Some(|p| format!("http://127.0.0.1:{p}")),
    true
);
origin_case!(allows_connections_without_origin_header, None, None, true);
origin_case!(
    rejects_malformed_origin_header,
    None,
    Some(|_| "not-a-url".into()),
    false
);
origin_case!(
    rejects_a_localhost_origin_on_another_port,
    None,
    Some(|p| format!("http://localhost:{}", p + 1)),
    false
);
origin_case!(
    rejects_a_port_less_localhost_origin,
    None,
    Some(|_| "http://localhost".into()),
    false
);
origin_case!(
    rejects_a_127_0_0_1_origin_on_another_port,
    None,
    Some(|p| format!("http://127.0.0.1:{}", p + 2)),
    false
);
origin_case!(
    allows_custom_allowed_origins_when_configured,
    Some(&["myapp.local"]),
    Some(|_| "http://myapp.local".into()),
    true
);
origin_case!(
    a_custom_allowed_list_does_not_open_other_loopback_ports,
    Some(&["myapp.local"]),
    Some(|p| format!("http://localhost:{}", p + 3)),
    false
);

// websocket-server.origins.test.ts

origin_case!(
    accepts_a_complete_origin_listed_in_the_setting,
    Some(&["https://dash.example.com"]),
    Some(|_| "https://dash.example.com".into()),
    true
);
origin_case!(
    matches_the_listed_origin_on_scheme_and_port_as_well,
    Some(&["https://dash.example.com"]),
    Some(|_| "http://dash.example.com:8080".into()),
    false
);
origin_case!(
    a_bare_localhost_entry_does_not_re_trust_other_loopback_ports,
    Some(&["localhost"]),
    Some(|p| format!("http://localhost:{}", p + 4)),
    false
);
origin_case!(
    still_honours_a_bare_non_loopback_host,
    Some(&["myapp.local"]),
    Some(|_| "http://myapp.local".into()),
    true
);

#[test]
fn splits_the_setting_into_origins_hosts_and_ignored_loopback_names() {
    let list = [
        " https://a.example ",
        "b.example",
        "localhost",
        "localhost:5173",
        "",
    ];
    let split = split_allowed_origins(&list.map(str::to_owned));
    assert_eq!(split.trusted_origins, ["https://a.example"]);
    assert_eq!(split.allowed_hosts, ["b.example", "localhost:5173"]);
    assert_eq!(split.ignored_loopback, ["localhost"]);
}

#[test]
fn blocks_auth_after_5_failed_attempts() {
    run(async {
        let (server, port) = started(secret()).await;
        let client = handshake(port, None).await;
        for attempt in 1..=6 {
            auth(&client, "wrong").await;
            wait_for(&client, "auth_error", attempt).await;
        }
        let limited = wait_for(&client, "auth_error", 6).await;
        assert!(limited["payload"]["retryAfter"].as_f64().unwrap() > 0.0);
        server.stop().await;
    });
}

#[test]
fn successful_auth_resets_lockout_counter() {
    run(async {
        let (server, port) = started(secret()).await;
        let client = handshake(port, None).await;
        for attempt in 1..=3 {
            auth(&client, "wrong").await;
            wait_for(&client, "auth_error", attempt).await;
        }
        auth(&client, "secret-token").await;
        wait_for(&client, "auth_success", 1).await;
        for attempt in 4..=8 {
            auth(&client, "wrong").await;
            let error = wait_for(&client, "auth_error", attempt).await;
            assert!(error["payload"]["retryAfter"].is_null());
        }
        auth(&client, "wrong").await;
        let locked = wait_for(&client, "auth_error", 9).await;
        assert!(locked["payload"]["retryAfter"].as_f64().unwrap() > 0.0);
        server.stop().await;
    });
}

// websocket-server.auth.test.ts

#[test]
fn does_not_embed_a_generated_bootstrap_token_when_command_auth_is_not_configured() {
    run(async {
        let (server, port) = started(DEFAULTS).await;
        assert_eq!(bootstrap(&page(port).await, "AUTH_TOKEN"), "null");
        server.stop().await;
    });
}

#[test]
fn does_not_embed_configured_auth_tokens_into_the_dashboard_html() {
    run(async {
        let (server, port) = started(secret()).await;
        let html = page(port).await;
        assert_eq!(bootstrap(&html, "AUTH_TOKEN"), "null");
        assert!(!html.contains("secret-token"));
        server.stop().await;
    });
}

#[test]
fn does_not_expose_command_handlers_unless_an_explicit_auth_token_is_configured() {
    run(async {
        let (server, port) = started(DEFAULTS).await;
        server.register_command_handler("reload_plugin", nothing());
        server.register_command_handler("clear_cache", nothing());
        assert_eq!(bootstrap(&page(port).await, "COMMANDS"), "[]");
        server.stop().await;
    });
}

#[test]
fn treats_empty_auth_tokens_as_unconfigured_read_only_mode() {
    run(async {
        let (server, port) = started(Options {
            auth_token: Some("   "),
            ..DEFAULTS
        })
        .await;
        server.register_command_handler("clear_cache", nothing());
        assert_eq!(bootstrap(&page(port).await, "COMMANDS"), "[]");
        let client = handshake(port, None).await;
        auth(&client, "").await;
        send(
            &client,
            r#"{"type":"command","payload":{"command":"clear_cache"}}"#,
        )
        .await;
        let refused = wait_for(&client, "error", 1).await;
        assert!(refused.to_string().contains("DASHBOARD_AUTH_TOKEN"));
        assert_eq!(server.get_authenticated_client_count(), 1);
        server.stop().await;
    });
}

#[test]
fn embeds_registered_command_handlers_when_an_explicit_auth_token_is_configured() {
    run(async {
        let (server, port) = started(secret()).await;
        server.register_command_handler("reload_plugin", nothing());
        server.register_command_handler("clear_cache", nothing());
        assert_eq!(
            bootstrap(&page(port).await, "COMMANDS"),
            r#"["clear_cache","reload_plugin"]"#
        );
        server.stop().await;
    });
}

#[test]
fn authenticates_command_mode_only_with_the_configured_token() {
    run(async {
        let (server, port) = started(secret()).await;
        let calls: Rc<RefCell<Vec<(String, String)>>> = Rc::default();
        server.register_command_handler("clear_cache", handler(|| Value::Null, calls.clone()));
        let client = handshake(port, None).await;
        auth(&client, "secret-token").await;
        wait_for(&client, "auth_success", 1).await;
        assert_eq!(server.get_authenticated_client_count(), 1);
        send(
            &client,
            r#"{"type":"command","payload":{"command":"clear_cache"}}"#,
        )
        .await;
        wait_for(&client, "command_result", 1).await;
        assert_eq!(calls.borrow().len(), 1);
        server.stop().await;
    });
}

#[test]
fn rejects_invalid_tokens_when_command_mode_is_configured() {
    run(async {
        let (server, port) = started(secret()).await;
        let client = handshake(port, None).await;
        auth(&client, "wrong-token").await;
        wait_for(&client, "auth_error", 1).await;
        assert_eq!(server.get_authenticated_client_count(), 0);
        server.stop().await;
    });
}

#[test]
fn keeps_command_execution_read_only_when_no_explicit_token_is_configured() {
    run(async {
        let (server, port) = started(DEFAULTS).await;
        let calls: Rc<RefCell<Vec<(String, String)>>> = Rc::default();
        server.register_command_handler("clear_cache", handler(|| Value::Null, calls.clone()));
        let client = handshake(port, None).await;
        send(
            &client,
            r#"{"type":"command","id":"cmd-1","payload":{"command":"clear_cache"}}"#,
        )
        .await;
        // Over the wire the refusal of a command is an `error` message.
        let refused = wait_for(&client, "error", 1).await;
        assert!(refused.to_string().contains("DASHBOARD_AUTH_TOKEN"));
        assert!(calls.borrow().is_empty());
        server.stop().await;
    });
}

#[test]
fn broadcast_authenticated_excludes_unauthenticated_clients() {
    run(async {
        let (server, port) = started(secret()).await;
        let outside = handshake(port, None).await;
        let inside = handshake(port, None).await;
        auth(&inside, "secret-token").await;
        wait_for(&inside, "auth_success", 1).await;
        let mut payload = Object::new();
        payload.insert("vaultId", "v1");
        let mut message = Object::new();
        message.insert("type", "vault:update");
        message.insert("payload", Value::Object(payload));
        server.broadcast_authenticated(message);
        wait_for(&inside, "vault:update", 1).await;
        // A pong comes after whatever was sent before it.
        send(&outside, r#"{"type":"ping"}"#).await;
        wait_for(&outside, "pong", 1).await;
        assert!(messages(&outside, "vault:update").is_empty());
        server.stop().await;
    });
}

// core/bind-host.test.ts

fn wildcard_env() -> Env {
    let mut env = Env::default();
    env.insert("BIND_HOST".to_owned(), "0.0.0.0".to_owned());
    env
}

#[test]
fn the_websocket_dashboard_binds_the_configured_host() {
    run(async {
        let server = WebSocketDashboardServer::new(
            WebSocketDashboardServerOptions {
                port: 0.0,
                bind_host: None,
                auth_token: None,
                metrics: Rc::new(MetricsCollector::new()),
                get_memory_stats: Rc::new(|| Ok(None)),
                get_plugins_stats: None,
                allowed_origins: None,
                allowed_hosts: None,
                max_auth_attempts: None,
                auth_lockout_ms: None,
            },
            &wildcard_env(),
        )
        .unwrap();
        server.start().await.unwrap();
        assert_eq!(
            server.test_address(),
            Some(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
        );
        server.stop().await;
    });
}

#[test]
fn the_prometheus_exporter_binds_the_configured_host() {
    run(async {
        let exporter = PrometheusMetrics::new(
            PrometheusOptions {
                port: 0.0,
                metrics: Rc::new(MetricsCollector::new()),
                get_memory_stats: Rc::new(|| Ok(None)),
                get_plugins_stats: None,
                bind_host: None,
                allowed_hosts: None,
            },
            &wildcard_env(),
        )
        .unwrap();
        exporter.start().await.unwrap();
        assert_eq!(
            exporter.test_address(),
            Some(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
        );
        exporter.stop().await;
    });
}

#[test]
fn memory_statistics_that_throw_in_the_metrics_interval_are_uncaught() {
    let uncaught: Rc<RefCell<Vec<String>>> = Rc::default();
    let seen = uncaught.clone();
    let hooks = sb_rt::Hooks {
        uncaught: Box::new(move |thrown| seen.borrow_mut().push(thrown.0.to_string())),
        ..Default::default()
    };
    sb_rt::run_with(hooks, async {
        WebSocketDashboardServer::test_manual_intervals();
        let throws = Rc::new(std::cell::Cell::new(true));
        let throwing = throws.clone();
        let server = WebSocketDashboardServer::new(
            WebSocketDashboardServerOptions {
                port: 0.0,
                bind_host: None,
                auth_token: Some("secret-token".to_owned()),
                metrics: Rc::new(MetricsCollector::new()),
                get_memory_stats: Rc::new(move || {
                    if throwing.get() {
                        Err(sb_contracts::AppError::new("no text"))
                    } else {
                        Ok(None)
                    }
                }),
                get_plugins_stats: None,
                allowed_origins: None,
                allowed_hosts: None,
                max_auth_attempts: None,
                auth_lockout_ms: None,
            },
            &Env::default(),
        )
        .unwrap();
        server.start().await.unwrap();
        let client = handshake(server.test_port(), None).await;
        auth(&client, "secret-token").await;
        wait_for(&client, "auth_success", 1).await;
        server.test_push_metrics();
        // The interval goes on: the next run sends, and it is the first that does.
        throws.set(false);
        server.test_push_metrics();
        wait_for(&client, "metrics", 1).await;
        assert_eq!(messages(&client, "metrics").len(), 1);
        server.stop().await;
    })
    .unwrap();
    assert_eq!(*uncaught.borrow(), ["no text"]);
}
