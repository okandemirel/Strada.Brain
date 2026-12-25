//! `core/daemon-dashboard-client.test.ts`. The original listens on loopback; here the transport
//! is passed in, so a stand-in keeps what the server would have received and answers for it.

// Unix: the tests use its modes, signals and `sleep`.
#![cfg(unix)]
// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_instance::core::daemon_dashboard_client::{
    DaemonOperatorClient, DashboardClientResolution, DashboardConfig, DashboardReadResult,
    FetchInit, FetchLike, FetchResponse, OperatorClientResolution, dashboard_base_url,
    resolve_daemon_dashboard_client, resolve_daemon_operator_client,
};
use sb_instance::core::operator_credential::{OperatorCredential, publish_operator_credential};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_replay::{TempDir, object};
use sb_rt::{Task, start};

#[derive(Clone)]
struct Seen {
    url: String,
    headers: Vec<(&'static str, String)>,
    body: Option<String>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

/// A server that answers every request with `status` and `body`.
fn server(status: f64, body: &'static str) -> (FetchLike, Rc<RefCell<Vec<Seen>>>) {
    let seen: Rc<RefCell<Vec<Seen>>> = Rc::default();
    let requests = seen.clone();
    let fetch: FetchLike = Rc::new(move |url: String, init: FetchInit| {
        requests.borrow_mut().push(Seen {
            url,
            headers: init
                .headers
                .iter()
                .map(|(k, v)| (*k, v.to_string_lossy()))
                .collect(),
            body: init.body,
        });
        settled(Ok(FetchResponse {
            ok: (200.0..300.0).contains(&status),
            status,
            text: Rc::new(move || settled(Ok(body.to_owned()))),
        }))
    });
    (fetch, seen)
}

fn block<T: Clone + 'static>(main: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(main).unwrap()
}

fn config(auth_token: Option<&str>, enabled: bool) -> DashboardConfig {
    DashboardConfig {
        bind_host: "127.0.0.1".to_owned(),
        enabled,
        port: 3100.0,
        auth_token: auth_token.map(str::to_owned),
    }
}

async fn published(file: &str, base_url: &str, pid: f64) {
    let credential = OperatorCredential {
        base_url: JsString::from(base_url),
        pid,
        token: JsString::from("t".repeat(43).as_str()),
    };
    let file = file.to_owned();
    start(async move { publish_operator_credential(&file, &credential).await })
        .await
        .unwrap();
}

async fn resolve(
    file: &str,
    config: DashboardConfig,
    fetch: FetchLike,
) -> OperatorClientResolution {
    start(resolve_daemon_operator_client(
        file.to_owned(),
        config,
        None,
        fetch,
    ))
    .await
}

async fn client(file: &str, config: DashboardConfig, fetch: FetchLike) -> DaemonOperatorClient {
    match resolve(file, config, fetch).await {
        OperatorClientResolution::Ok { client } => client,
        OperatorClientResolution::Unavailable { message } => panic!("{message}"),
    }
}

fn unavailable(resolution: &OperatorClientResolution) -> &str {
    match resolution {
        OperatorClientResolution::Unavailable { message } => message,
        OperatorClientResolution::Ok { .. } => panic!("expected a refusal"),
    }
}

fn ok(body: &str) -> DashboardReadResult {
    DashboardReadResult::Ok {
        body: json::parse(body).unwrap(),
    }
}

#[test]
fn connects_to_loopback_when_the_dashboard_binds_a_wildcard_address() {
    assert_eq!(
        dashboard_base_url("0.0.0.0", 3100.0),
        "http://127.0.0.1:3100"
    );
    assert_eq!(dashboard_base_url("::", 3100.0), "http://[::1]:3100");
}

#[test]
fn uses_a_concrete_bind_address_as_is_bracketing_ipv6() {
    assert_eq!(
        dashboard_base_url("127.0.0.1", 3100.0),
        "http://127.0.0.1:3100"
    );
    assert_eq!(dashboard_base_url("::1", 3100.0), "http://[::1]:3100");
    assert_eq!(
        dashboard_base_url("strada.internal", 3200.0),
        "http://strada.internal:3200"
    );
}

#[test]
fn refuses_when_the_dashboard_is_disabled_rather_than_guessing_a_daemon_state() {
    let (fetch, _) = server(200.0, "{}");
    let resolution = resolve_daemon_dashboard_client(&config(None, false), None, fetch);
    assert!(matches!(
        resolution,
        DashboardClientResolution::Unavailable { .. }
    ));
}

#[test]
fn sends_the_configured_dashboard_token_as_a_bearer_and_none_when_unset() {
    let (fetch, seen) = server(200.0, r#"{"running":true}"#);
    let resolved = |token: Option<&str>, host: &str| {
        let mut config = config(token, true);
        config.bind_host = host.to_owned();
        match resolve_daemon_dashboard_client(&config, None, fetch.clone()) {
            DashboardClientResolution::Ok { client } => client,
            DashboardClientResolution::Unavailable { message } => panic!("{message}"),
        }
    };
    let with_token = resolved(Some("tok-123"), "0.0.0.0");
    let without_token = resolved(None, "127.0.0.1");
    block(async move {
        assert_eq!(
            with_token.get_json("/api/daemon").await,
            ok(r#"{"running":true}"#)
        );
        assert!(matches!(
            without_token.get_json("/api/daemon").await,
            DashboardReadResult::Ok { .. }
        ));
    });
    let sent: Vec<Option<String>> = seen
        .borrow()
        .iter()
        .map(|s| s.header("authorization").map(str::to_owned))
        .collect();
    assert_eq!(sent, [Some("Bearer tok-123".to_owned()), None]);
}

#[test]
fn posts_json_to_the_url_the_credential_names_with_the_token_in_its_header_only() {
    let dir = TempDir::new().unwrap();
    let file = dir.join("k.operator.json");
    let (fetch, seen) = server(200.0, r#"{"status":"reset"}"#);
    block(async move {
        published(&file, "http://127.0.0.1:41000", 1234.0).await;
        let client = client(&file, config(Some("bearer-9"), true), fetch).await;
        let posted = client
            .post_json("/api/daemon/budget/reset", &Object::new(), None)
            .unwrap()
            .await;
        assert_eq!(posted, ok(r#"{"status":"reset"}"#));
    });
    let seen = seen.borrow();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].url,
        "http://127.0.0.1:41000/api/daemon/budget/reset"
    );
    assert_eq!(seen[0].body.as_deref(), Some("{}"));
    let token = "t".repeat(43);
    assert_eq!(seen[0].header("content-type"), Some("application/json"));
    assert_eq!(
        seen[0].header("x-strada-operator-token"),
        Some(token.as_str())
    );
    assert_eq!(seen[0].header("authorization"), Some("Bearer bearer-9"));
}

#[test]
fn keeps_a_refusals_json_body_so_a_409_or_404_can_say_more_than_its_error_line() {
    let dir = TempDir::new().unwrap();
    let file = dir.join("k.operator.json");
    let body = r#"{"error":"A memory:consolidate job is already running: j-1","jobId":"j-1"}"#;
    let (fetch, _) = server(409.0, body);
    block(async move {
        published(&file, "http://127.0.0.1:41000", 1.0).await;
        let client = client(&file, config(None, true), fetch).await;
        let posted = client
            .post_json("/api/consolidation/run", &Object::new(), None)
            .unwrap()
            .await;
        assert_eq!(
            posted,
            DashboardReadResult::Refused {
                status: 409.0,
                message: JsString::from(
                    "the dashboard at http://127.0.0.1:41000 refused POST /api/consolidation/run: A memory:consolidate job is already running: j-1"
                ),
                body: Some(object([
                    (
                        "error",
                        Value::from("A memory:consolidate job is already running: j-1")
                    ),
                    ("jobId", "j-1".into()),
                ])),
            }
        );
    });
}

#[test]
fn reads_a_job_from_the_same_runtime_through_the_read_gates() {
    let dir = TempDir::new().unwrap();
    let file = dir.join("k.operator.json");
    let (fetch, seen) = server(200.0, "{}");
    block(async move {
        published(&file, "http://127.0.0.1:41000", 1.0).await;
        let client = client(&file, config(Some("bearer-9"), true), fetch).await;
        assert!(matches!(
            client.get_json("/api/daemon/jobs/j-1").await,
            DashboardReadResult::Ok { .. }
        ));
    });
    let seen = seen.borrow();
    assert_eq!(seen[0].url, "http://127.0.0.1:41000/api/daemon/jobs/j-1");
    assert_eq!(seen[0].header("authorization"), Some("Bearer bearer-9"));
    assert_eq!(seen[0].header("x-strada-operator-token"), None);
}

#[test]
fn names_the_file_and_what_its_absence_can_mean() {
    let dir = TempDir::new().unwrap();
    let file = dir.join("missing.operator.json");
    let (fetch, _) = server(200.0, "{}");
    block(async move {
        let resolution = resolve(&file, config(None, true), fetch.clone()).await;
        assert!(unavailable(&resolution).contains(&format!(
            "at {file}: Strada is not running from this install, runs as another OS user, or uses a different config root"
        )));
        let disabled = resolve(&file, config(None, false), fetch).await;
        assert!(unavailable(&disabled).contains("DASHBOARD_ENABLED"));
    });
}

#[test]
fn refuses_a_credential_it_cannot_read_or_use() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let garbage = dir.join("garbage.json");
    std::fs::write(&garbage, "not json").unwrap();
    let (fetch, _) = server(200.0, "{}");
    block(async move {
        let unreadable = resolve(&root, config(None, true), fetch.clone()).await;
        assert!(
            unavailable(&unreadable)
                .contains(&format!("cannot read the operator credential at {root}"))
        );
        let invalid = resolve(&garbage, config(None, true), fetch).await;
        assert!(unavailable(&invalid).contains("restarting Strada rewrites it"));
    });
}
