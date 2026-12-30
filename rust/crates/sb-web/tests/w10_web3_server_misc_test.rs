//! `dashboard/server.malformed-params.test.ts`, `server.webhook-auth.test.ts`, the
//! `DashboardServer` cases of `listeners.host-header.test.ts` and of `core/bind-host.test.ts`,
//! and the embedded files.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web3_server_support;

use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_daemon::daemon::triggers::webhook_trigger::WebhookTrigger;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_testkit::test_helpers::create_fake_vault;
use sb_web::dashboard::canvas_storage::CanvasStorage;
use sb_web::dashboard::server::{
    DASHBOARD_HTML, DASHBOARD_SCRIPT, DaemonWiring, ExtendedServices, SCRIPT_HASH,
};
use sb_web::dashboard::server_types::{DashboardOrchestratorSessions, DashboardSoulLoader};
use serde_json::json;

use w10_web3_server_support::*;

fn case<F: std::future::Future<Output = ()> + 'static>(body: F) {
    sb_rt::run(async {
        no_identities();
        body.await;
    })
    .unwrap();
}

// ─── server.malformed-params.test.ts ─────────────────────────────────────────

/// A soul loader whose profiles can be deleted.
struct Souls;

impl DashboardSoulLoader for Souls {
    fn get_content(&self) -> Result<String, AppError> {
        Ok(String::new())
    }
    fn get_active_profile(&self) -> Result<String, AppError> {
        Ok("default".to_owned())
    }
    fn get_profiles(&self) -> Result<Vec<String>, AppError> {
        Ok(Vec::new())
    }
    fn get_channel_overrides(&self) -> Result<Vec<(String, String)>, AppError> {
        Ok(Vec::new())
    }
    fn switch_profile(&self, _: String) -> LocalFuture<'static, Result<bool, AppError>> {
        Box::pin(std::future::ready(Ok(true)))
    }
    fn save_profile(&self, _: String, _: String) -> LocalFuture<'static, Result<bool, AppError>> {
        Box::pin(std::future::ready(Ok(true)))
    }
    fn delete_profile(&self, _: String) -> LocalFuture<'static, Result<bool, AppError>> {
        Box::pin(std::future::ready(Ok(true)))
    }
}

/// The owner of a two-identity instance, so that owner-only routes reach their handler.
async fn parameterised() -> (Server, u16) {
    shared_instance();
    let s = server();
    let registry = VaultRegistry::new();
    // A real vault id, so that the second parameter of the two-parameter routes is reached.
    let mut vault = create_fake_vault();
    vault.id = "v".to_owned();
    vault.root_path = "/nonexistent-vault-root".to_owned();
    registry.register(Rc::new(vault), None).unwrap();
    s.server.register_vault_registry(registry).unwrap();
    let db = sb_sqlite::Db::spawn().unwrap();
    let handle = db.open(&s.home.join("canvas.db")).unwrap();
    s.server
        .set_canvas_storage(Rc::new(CanvasStorage::new(db, handle).unwrap()));
    s.server.register_extended_services(ExtendedServices {
        soul_loader: Some(Rc::new(Souls)),
        ..Default::default()
    });
    let port = s.listen().await;
    (s, port)
}

fn undecodable(method: &'static str, path: &'static str) {
    sb_rt::run(async move {
        let (s, port) = parameterised().await;
        let mut request = as_profile(OWNER);
        request.extend(headers(&[("Content-Type", "application/json")]));
        if method != "GET" {
            request.extend(headers(&[("Origin", &format!("http://127.0.0.1:{port}"))]));
        }
        let body = if matches!(method, "GET" | "DELETE") {
            ""
        } else {
            "{}"
        };
        let reply = send(port, method, path, &request, body).await;
        assert_eq!(reply.status, 400, "{method} {path}: {}", reply.text());
        // Still serving.
        assert_eq!(get(port, "/health").await.status, 200);
        s.stop().await;
    })
    // A throw that escaped a handler would be the runtime's.
    .unwrap();
}

macro_rules! answers_400 {
    ($($name:ident: $method:literal $path:literal;)*) => {$(
        #[test]
        fn $name() {
            undecodable($method, $path);
        }
    )*};
}

answers_400! {
    get_monitor_task_answers_400: "GET" "/api/monitor/task/%";
    post_monitor_task_approve_answers_400: "POST" "/api/monitor/task/%/approve";
    post_monitor_task_skip_answers_400: "POST" "/api/monitor/task/%/skip";
    get_canvas_project_answers_400: "GET" "/api/canvas/project/%";
    post_canvas_export_answers_400: "POST" "/api/canvas/%/export";
    get_canvas_answers_400: "GET" "/api/canvas/%";
    put_canvas_answers_400: "PUT" "/api/canvas/%";
    delete_canvas_answers_400: "DELETE" "/api/canvas/%";
    post_skill_enable_answers_400: "POST" "/api/skills/%/enable";
    post_skill_disable_answers_400: "POST" "/api/skills/%/disable";
    delete_personality_profile_answers_400: "DELETE" "/api/personality/profiles/%";
    delete_vault_answers_400: "DELETE" "/api/vaults/%";
    get_vault_canvas_answers_400: "GET" "/api/vaults/%/canvas";
    post_vault_regenerate_canvas_answers_400: "POST" "/api/vaults/%/regenerate-canvas";
    get_vault_symbols_by_name_answers_400: "GET" "/api/vaults/%/symbols/by-name?q=x";
    get_vault_symbol_callers_answers_400: "GET" "/api/vaults/%/symbols/s/callers";
    get_symbol_callers_of_a_vault_answers_400: "GET" "/api/vaults/v/symbols/%/callers";
    post_vault_symbol_summarize_answers_400: "POST" "/api/vaults/%/symbols/s/summarize";
    post_symbol_summarize_of_a_vault_answers_400: "POST" "/api/vaults/v/symbols/%/summarize";
    get_vault_note_backlinks_answers_400: "GET" "/api/vaults/%/notes/n/backlinks";
    get_note_backlinks_of_a_vault_answers_400: "GET" "/api/vaults/v/notes/%/backlinks";
    get_vault_stats_answers_400: "GET" "/api/vaults/%/stats";
    get_vault_tree_answers_400: "GET" "/api/vaults/%/tree";
    get_vault_file_answers_400: "GET" "/api/vaults/%/file";
    get_vault_search_answers_400: "GET" "/api/vaults/%/search";
    post_vault_sync_answers_400: "POST" "/api/vaults/%/sync";
    get_workspace_history_answers_400: "GET" "/api/workspace/history/%";
}

/// Sessions that cannot be read.
struct Unreadable;

impl DashboardOrchestratorSessions for Unreadable {
    fn get_sessions(&self) -> Result<Vec<(String, f64, f64)>, AppError> {
        Err(AppError::new("stored column is not JSON"))
    }
}

// The original's thrower is `configSnapshot`, which cannot fail here: a service that can.
#[test]
fn answers_500_not_an_uncaught_exception_when_any_handler_throws() {
    case(async {
        let s = server();
        s.server.register_extended_services(ExtendedServices {
            orchestrator_sessions: Some(Rc::new(Unreadable)),
            ..Default::default()
        });
        let port = s.listen().await;
        let reply = get(port, "/api/sessions").await;
        assert_eq!(reply.status, 500, "{}", reply.text());
        assert!(!reply.text().contains("stored column"), "{}", reply.text());
        assert_eq!(get(port, "/health").await.status, 200);
        s.stop().await;
    });
}

// ─── server.webhook-auth.test.ts ─────────────────────────────────────────────

/// A server with a dashboard token and one webhook trigger.
async fn webhooks() -> (Server, u16, Rc<WebhookTrigger>) {
    let s = Setup {
        dashboard_token: Some("dashboard-token".to_owned()),
        ..Default::default()
    }
    .build();
    let trigger = Rc::new(WebhookTrigger::new("ci", &"run it".into(), None));
    s.server.set_daemon_context(DaemonWiring {
        webhook_secret: Some("hook-secret".to_owned()),
        webhook_triggers: Some(vec![("ci".to_owned(), trigger.clone())]),
        ..Default::default()
    });
    let port = s.listen().await;
    (s, port, trigger)
}

async fn build(port: u16, path: &str, credential: &[(&str, &str)]) -> Reply {
    let mut all = headers(&[("Content-Type", "application/json")]);
    all.extend(headers(credential));
    send(port, "POST", path, &all, r#"{"action":"build"}"#).await
}

fn pushed(trigger: &WebhookTrigger) -> bool {
    use sb_contracts::daemon::daemon_types::ITrigger;
    trigger.should_fire(0.0).unwrap()
}

#[test]
fn accepts_x_webhook_secret_alone() {
    use sb_contracts::daemon::daemon_types::ITrigger;
    case(async {
        let (s, port, trigger) = webhooks().await;
        let reply = build(port, "/api/webhook", &[("X-Webhook-Secret", "hook-secret")]).await;
        assert_eq!(reply.status, 200, "{}", reply.text());
        // One event, `build`, with no source.
        let description = trigger.preview_fire_description(0.0).unwrap().unwrap();
        assert_eq!(
            description.to_string_lossy(),
            "Webhook received: build. 1 event(s). Action: run it"
        );
        s.stop().await;
    });
}

#[test]
fn still_refuses_a_request_with_neither_credential_or_a_wrong_secret() {
    case(async {
        let (s, port, trigger) = webhooks().await;
        assert_eq!(build(port, "/api/webhook", &[]).await.status, 401);
        let wrong = build(port, "/api/webhook", &[("X-Webhook-Secret", "wrong")]).await;
        assert_eq!(wrong.status, 401);
        assert!(!pushed(&trigger));
        s.stop().await;
    });
}

#[test]
fn still_accepts_the_dashboard_bearer_on_the_webhook_route() {
    case(async {
        let (s, port, _trigger) = webhooks().await;
        let bearer = [("Authorization", "Bearer dashboard-token")];
        assert_eq!(build(port, "/api/webhook", &bearer).await.status, 200);
        s.stop().await;
    });
}

#[test]
fn does_not_extend_the_exemption_to_neighbouring_paths() {
    case(async {
        let (s, port, _trigger) = webhooks().await;
        let secret = [("X-Webhook-Secret", "hook-secret")];
        assert_eq!(build(port, "/api/webhooks", &secret).await.status, 401);
        s.stop().await;
    });
}

// ─── listeners.host-header.test.ts ───────────────────────────────────────────

async fn asked(port: u16, path: &str, host: &str) -> Reply {
    send(port, "GET", path, &headers(&[("Host", host)]), "").await
}

#[test]
fn refuses_get_api_config_for_a_foreign_host_and_serves_it_for_loopback() {
    case(async {
        let s = Setup {
            bind_host: Some("127.0.0.1".to_owned()),
            allowed_hosts: Some(Vec::new()),
            ..Default::default()
        }
        .build();
        let port = s.listen().await;
        let evil = format!("evil.test:{port}");
        let foreign = asked(port, "/api/config", &evil).await;
        assert_eq!(foreign.status, 403);
        assert!(foreign.text().contains("HTTP_ALLOWED_HOSTS"));
        assert_eq!(asked(port, "/", &evil).await.status, 403);
        for host in ["localhost", "127.0.0.1"] {
            let reply = asked(port, "/api/config", &format!("{host}:{port}")).await;
            assert_eq!(reply.status, 200, "{host}");
        }
        s.stop().await;
    });
}

#[test]
fn serves_the_hosts_named_by_http_allowed_hosts() {
    case(async {
        let s = Setup {
            bind_host: Some("127.0.0.1".to_owned()),
            env: headers(&[("HTTP_ALLOWED_HOSTS", "strada.example,strada-brain")]),
            ..Default::default()
        }
        .build();
        let port = s.listen().await;
        let status = async |path: &str, host: &str| asked(port, path, host).await.status;
        assert_eq!(status("/api/config", "strada.example").await, 200);
        assert_eq!(status("/health", "strada-brain:3100").await, 200);
        assert_eq!(status("/api/config", "evil.example").await, 403);
        s.stop().await;
    });
}

// ─── core/bind-host.test.ts ──────────────────────────────────────────────────

/// The address a server started under `env` listens on.
fn bound(env: &'static [(&'static str, &'static str)], expected: &'static str) {
    case(async move {
        let s = Setup {
            env: headers(env),
            ..Default::default()
        }
        .build();
        s.listen().await;
        assert_eq!(
            s.server.test_bound_address().map(|a| a.to_string()),
            Some(expected.to_owned())
        );
        s.stop().await;
    });
}

#[test]
fn the_dashboard_server_binds_the_configured_host() {
    bound(&[("BIND_HOST", "0.0.0.0")], "0.0.0.0");
}

#[test]
fn still_binds_loopback_when_bind_host_is_unset() {
    bound(&[], "127.0.0.1");
}

// ─── The embedded files ──────────────────────────────────────────────────────

/// `dashboard.jobs.test.ts` and `dashboard.token.test.ts` keep testing
/// `src/dashboard/templates/dashboard.js`: the served script is that file, and the page is the
/// original's byte for byte.
#[test]
fn the_page_and_its_script_are_the_originals_and_the_hash_is_the_scripts() {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let page = include_str!("../src/dashboard/templates/dashboard.html");
    let original = include_str!("../../../../src/dashboard/templates/dashboard.html");
    assert_eq!(page.as_bytes(), original.as_bytes());
    let script = include_str!("../../../../src/dashboard/templates/dashboard.js");
    assert_eq!(DASHBOARD_SCRIPT.as_bytes(), script.as_bytes());
    let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(script.as_bytes()));
    assert_eq!(*SCRIPT_HASH, hash);
    assert_eq!(
        *DASHBOARD_HTML,
        original.replacen("__DASHBOARD_SCRIPT__", script, 1)
    );
    // The policy the page is served under names that hash.
    case(async move {
        let s = server();
        let port = s.listen().await;
        let reply = get(port, "/").await;
        assert_eq!(reply.text(), *DASHBOARD_HTML);
        let policy = reply.header("content-security-policy").unwrap().to_owned();
        assert!(policy.contains(&format!("'sha256-{hash}'")), "{policy}");
        assert_eq!(json!(reply.status), 200);
        s.stop().await;
    });
}
