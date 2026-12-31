//! `dashboard/server.test.ts`: the `DashboardServer` cases. The two that read the logger are
//! in `w10_web3_server_log_test`, the shared-instance ones in `w10_web3_server_identity_test`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web3_server_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::daemon::daemon_types::TriggerType;
use sb_contracts::learning::types::Instinct;
use sb_contracts::vault::vault_interface::VaultUpdate;
use sb_js::json::{self, Object};
use sb_learning::learning::runtime_artifact_manager::RuntimeArtifactEvaluationInput;
use sb_learning::learning::runtime_artifact_manager::RuntimeArtifactManager;
use sb_learning::learning::storage::learning_storage::{LearningStorage, WeeklyEvent};
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_testkit::test_helpers::create_fake_vault;
use sb_web::channels::web::transport::http::Exchange;
use sb_web::dashboard::server::{CoreServices, DaemonWiring, ExtendedServices};
use sb_web::dashboard::server_types::{DashboardEmbeddingStatusProvider, DashboardProviderRouter};
use sb_web::dashboard::test_hooks::serve;
use serde_json::{Value, json};

use common::TempDir;
use w10_web3_server_support::daemon::Daemon;
use w10_web3_server_support::fakes::*;
use w10_web3_server_support::memory::{Memory, Sound};
use w10_web3_server_support::*;

/// Runs a case on an instance with no web identity.
fn case<F: std::future::Future<Output = ()> + 'static>(body: F) {
    sb_rt::run(async {
        no_identities();
        body.await;
    })
    .unwrap();
}

/// Every named member of `expected` is in `actual` with that value.
fn contains(actual: &Value, expected: &Value) {
    for (key, value) in expected.as_object().unwrap() {
        assert_eq!(&actual[key], value, "{key} of {actual}");
    }
}

/// `toEqual([objectContaining(…), …])`.
fn list_of(actual: &Value, expected: &[Value]) {
    assert_eq!(actual.as_array().unwrap().len(), expected.len(), "{actual}");
    for (at, expected) in expected.iter().enumerate() {
        contains(&actual[at], expected);
    }
}

fn extended(s: &Server, services: ExtendedServices) {
    s.server.register_extended_services(services);
}

async fn json_of(port: u16, path: &str) -> Value {
    let reply = get(port, path).await;
    assert_eq!(reply.status, 200, "{path}: {}", reply.text());
    reply.json()
}

#[test]
fn serves_health_endpoint() {
    case(async {
        let s = server();
        let port = s.listen().await;
        assert_eq!(json_of(port, "/health").await["status"], "ok");
        s.stop().await;
    });
}

#[test]
fn serves_metrics_endpoint() {
    case(async {
        let s = server();
        s.metrics.record_message();
        s.metrics.record_token_usage(100.0, 50.0, "claude");
        let port = s.listen().await;
        let data = json_of(port, "/api/metrics").await;
        assert_eq!(data["totalMessages"], 1);
        assert_eq!(data["totalTokens"]["input"], 100);
        assert_eq!(data["providerName"], "claude");
        s.stop().await;
    });
}

#[test]
fn overlays_the_active_foreground_task_count_onto_metrics() {
    case(async {
        let s = server();
        extended(
            &s,
            ExtendedServices {
                task_manager: Some(Rc::new(Tasks {
                    tasks: Vec::new(),
                    foreground: 2.0,
                })),
                ..Default::default()
            },
        );
        let port = s.listen().await;
        assert_eq!(json_of(port, "/api/metrics").await["activeSessions"], 2);
        s.stop().await;
    });
}

#[test]
fn serves_dashboard_html() {
    case(async {
        let s = server();
        let port = s.listen().await;
        let reply = get(port, "/").await;
        assert_eq!(reply.status, 200);
        assert!(reply.text().contains("Strada Brain Dashboard"));
        assert!(reply.text().contains("api/metrics"));
        s.stop().await;
    });
}

#[test]
fn returns_404_for_unknown_routes() {
    case(async {
        let s = server();
        let port = s.listen().await;
        assert_eq!(get(port, "/unknown").await.status, 404);
        s.stop().await;
    });
}

#[test]
fn merges_orchestrator_sessions_with_active_foreground_tasks() {
    case(async {
        let s = server();
        let mut channel = sb_testkit::test_helpers::create_mock_channel();
        channel.name = "web".to_owned();
        s.server.register_services(CoreServices {
            channel: Some(Rc::new(channel)),
            ..Default::default()
        });
        let mine = |id: &str, chat: &str, channel: &str, title: &str, at: f64, to: f64| {
            let mut one = task(id, chat, channel, title);
            (one.created_at, one.updated_at) = (at, to);
            one
        };
        extended(
            &s,
            ExtendedServices {
                orchestrator_sessions: Some(Rc::new(Sessions(vec![(
                    "chat-1".to_owned(),
                    2_000.0,
                    3.0,
                )]))),
                task_manager: Some(Rc::new(Tasks {
                    tasks: vec![
                        mine(
                            "task-1",
                            "chat-1",
                            "web",
                            "Existing session task",
                            1_000.0,
                            3_000.0,
                        ),
                        mine(
                            "task-2",
                            "chat-2",
                            "telegram",
                            "Standalone task",
                            1_500.0,
                            2_500.0,
                        ),
                        mine(
                            "task-daemon",
                            "daemon",
                            "daemon",
                            "Ignored daemon task",
                            1_000.0,
                            4_000.0,
                        ),
                    ],
                    foreground: 2.0,
                })),
                ..Default::default()
            },
        );
        let port = s.listen().await;
        let data = json_of(port, "/api/sessions").await;
        assert_eq!(data["count"], 2);
        list_of(
            &data["sessions"],
            &[
                json!({"id": "chat-1", "channel": "web", "startedAt": 1000, "lastActivity": 3000,
                    "messageCount": 3, "activeTaskCount": 1}),
                json!({"id": "chat-2", "channel": "telegram", "startedAt": 1500,
                    "lastActivity": 2500, "messageCount": 1, "activeTaskCount": 1}),
            ],
        );
        s.stop().await;
    });
}

/// The gate alone, on a server that never listened: what it says, and what it answered.
async fn gate(server: &Server, request: &[(&str, &str)]) -> (bool, Option<Reply>) {
    let verdict = Rc::new(Cell::new(false));
    let (seen, dashboard) = (verdict.clone(), server.server.clone());
    let listener = serve(Rc::new(move |ex: Exchange| {
        let allowed = dashboard.test_require_trusted_dashboard_mutation(&ex);
        seen.set(allowed);
        if allowed {
            // The gate wrote nothing, or this would not be the answer.
            assert!(!ex.res.headers_sent());
            ex.res.write_head(299, &[]).unwrap();
            ex.res.end(b"");
        }
    }))
    .unwrap();
    let reply = send(listener.port(), "POST", "/", &headers(request), "").await;
    drop(listener.close());
    let allowed = verdict.get();
    (allowed, (reply.status != 299).then_some(reply))
}

fn on_port_3100() -> Server {
    Setup {
        port: 3100,
        trusted_browser_ports: vec![3000.0],
        ..Default::default()
    }
    .build()
}

#[test]
fn allows_tokenless_mutable_requests_from_trusted_origins() {
    case(async {
        let s = on_port_3100();
        let (allowed, answered) = gate(&s, &[("origin", "http://localhost:3000")]).await;
        assert!(allowed);
        assert!(answered.is_none());
    });
}

#[test]
fn rejects_a_tokenless_mutable_request_from_an_untrusted_loopback_port() {
    case(async {
        let s = on_port_3100();
        for origin in [
            "http://localhost:9999",
            "http://127.0.0.1:5173",
            "http://localhost",
        ] {
            assert!(!gate(&s, &[("origin", origin)]).await.0, "{origin}");
        }
        // …and its own page, plus the portal's, are still accepted.
        for origin in ["http://localhost:3100", "http://127.0.0.1:3000"] {
            assert!(gate(&s, &[("origin", origin)]).await.0, "{origin}");
        }
    });
}

#[test]
fn rejects_tokenless_mutable_requests_without_trusted_origin_metadata() {
    case(async {
        let s = server();
        let (allowed, answered) = gate(&s, &[]).await;
        assert!(!allowed);
        let answered = answered.unwrap();
        assert_eq!(answered.status, 403);
        assert_eq!(answered.header("content-type"), Some("application/json"));
    });
}

type Listener = Rc<dyn Fn(VaultUpdate)>;

#[test]
fn forwards_vault_updates_of_runtime_registered_vaults_to_the_websocket_dashboard() {
    use sb_web::dashboard::websocket_server::{
        WebSocketDashboardServer, WebSocketDashboardServerOptions,
    };
    case(async {
        let s = server();
        let ws = WebSocketDashboardServer::new(
            WebSocketDashboardServerOptions {
                port: 0.0,
                bind_host: Some("127.0.0.1".to_owned()),
                auth_token: None,
                metrics: s.metrics.clone(),
                get_memory_stats: Rc::new(|| Ok(None)),
                get_plugins_stats: None,
                allowed_origins: None,
                allowed_hosts: None,
                max_auth_attempts: None,
                auth_lockout_ms: None,
            },
            &Default::default(),
        )
        .unwrap();
        ws.start().await.unwrap();
        let port = ws.test_port();
        let registry = VaultRegistry::new();
        s.server.set_ws_server(ws.clone()).unwrap();
        s.server.register_vault_registry(registry.clone()).unwrap();

        let client = ws_client::Client::connect(port);
        client
            .write(
                format!(
                    "GET /ws HTTP/1.1\r\nHost: localhost:{port}\r\nUpgrade: websocket\r\n\
                     Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
                     Sec-WebSocket-Version: 13\r\nOrigin: http://localhost:{port}\r\n\r\n"
                )
                .as_bytes(),
            )
            .await;
        ws_client::until("the handshake", || client.state.borrow().upgraded).await;

        // Registered after the server was wired.
        let listeners: Rc<RefCell<Vec<Listener>>> = Rc::default();
        let kept = listeners.clone();
        let mut late = create_fake_vault();
        late.id = "generic:late".to_owned();
        late.root_path = "/tmp/late".to_owned();
        late.on_update = sb_testkit::spy::Spy::new(move |listener| {
            kept.borrow_mut().push(Rc::clone(listener));
            let unsubscribe: Rc<dyn Fn()> = Rc::new(|| ());
            Ok(unsubscribe)
        });
        registry.register(Rc::new(late), None).unwrap();
        for listener in listeners.borrow().iter() {
            listener(VaultUpdate {
                vault_id: "generic:late".to_owned(),
                changed_paths: vec!["Assets/Late.cs".to_owned()],
            });
        }

        ws_client::until("the update", || {
            client
                .state
                .borrow()
                .got
                .iter()
                .any(|frame| frame.contains("vault:update"))
        })
        .await;
        let frame = client
            .state
            .borrow()
            .got
            .iter()
            .find(|frame| frame.contains("vault:update"))
            .unwrap()
            .clone();
        for part in [
            r#""type":"vault:update""#,
            r#""payload":{"vaultId":"generic:late","changedPaths":["Assets/Late.cs"]}"#,
        ] {
            assert!(frame.replace('\\', "").contains(part), "{frame}");
        }
        client.destroy();
        ws.stop().await;
    });
}

#[allow(dead_code, clippy::string_slice)]
#[path = "w10_web4_support/client.rs"]
mod ws_client;

#[test]
fn returns_trigger_objects_compatible_with_dashboard_view_contracts() {
    case(async {
        let s = server();
        s.server.set_daemon_context(DaemonWiring {
            registry: Some(registry(vec![Trigger {
                name: "nightly-scan",
                r#type: TriggerType::Cron,
                next_run: Some(1_773_774_000_000.0),
            }])),
            ..Default::default()
        });
        let port = s.listen().await;
        let data = json_of(port, "/api/triggers").await;
        assert_eq!(data.as_object().unwrap().len(), 1);
        list_of(
            &data["triggers"],
            &[
                json!({"id": "nightly-scan", "name": "nightly-scan", "type": "cron",
                "enabled": true, "state": "active", "fireCount": 0}),
            ],
        );
        s.stop().await;
    });
}

struct Embeddings;

impl DashboardEmbeddingStatusProvider for Embeddings {
    fn get_status(&self) -> Result<json::Value, AppError> {
        Ok(js(&json!({
            "state": "active", "ragEnabled": true, "configuredProvider": "auto",
            "resolvedProviderName": "Gemini:gemini-embedding-2-preview",
            "resolutionSource": "auto-fallback:gemini", "activeDimensions": 3072,
            "verified": true, "usingHashFallback": false
        })))
    }
}

fn kimi(models: &[&str]) -> Value {
    json!({"name": "kimi", "label": "Kimi (Moonshot)", "defaultModel": "kimi-for-coding",
        "configured": true, "models": models})
}

#[test]
fn returns_provider_payloads_for_the_settings_page_and_the_model_selector() {
    case(async {
        let s = server();
        let mut with_models = kimi(&["kimi-for-coding", "kimi-fast"]);
        with_models["activeModel"] = "kimi-for-coding".into();
        extended(
            &s,
            ExtendedServices {
                provider_manager: Some(Rc::new(Providers {
                    available: json!([kimi(&["kimi-for-coding"])]),
                    with_models: Some(json!([with_models])),
                    candidates: Some(json!([kimi(&["kimi-for-coding"])])),
                    active: Some(json!({
                        "provider": "kimi", "providerName": "kimi", "model": "kimi-for-coding",
                        "isDefault": false, "selectionMode": "strada-preference-bias",
                        "executionPolicyNote": "Strada remains the control plane. This selection biases routing toward the preferred provider/model, but planning, execution, review, and synthesis may still route dynamically unless an explicit hard pin is requested."
                    })),
                    ..Default::default()
                })),
                embedding_status_provider: Some(Rc::new(Embeddings)),
                ..Default::default()
            },
        );
        let port = s.listen().await;
        let available = json_of(port, "/api/providers/available").await;
        contains(&available["providers"][0], &kimi(&["kimi-for-coding"]));

        let active = json_of(port, "/api/providers/active?chatId=chat-1").await;
        contains(
            &active["active"],
            &json!({"provider": "kimi", "providerName": "kimi", "model": "kimi-for-coding",
                "isDefault": false, "selectionMode": "strada-preference-bias"}),
        );
        let note = active["active"]["executionPolicyNote"].as_str().unwrap();
        assert!(note.contains("Strada remains the control plane"));
        list_of(
            &active["executionPool"],
            &[json!({"name": "kimi", "defaultModel": "kimi-for-coding"})],
        );

        let rag = json_of(port, "/api/rag/status").await;
        contains(
            &rag["status"],
            &json!({"state": "active", "configuredProvider": "auto",
                "resolvedProviderName": "Gemini:gemini-embedding-2-preview",
                "resolutionSource": "auto-fallback:gemini", "activeDimensions": 3072,
                "verified": true, "usingHashFallback": false}),
        );
        s.stop().await;
    });
}

fn snapshot(values: Value) -> Rc<dyn Fn() -> Object> {
    Rc::new(move || js(&values).as_object().unwrap().clone())
}

#[test]
fn returns_config_catalog_metadata_for_the_admin_config_page() {
    case(async {
        let s = server();
        extended(
            &s,
            ExtendedServices {
                config_snapshot: Some(snapshot(json!({
                    "unityProjectPath": "/Users/test/Game",
                    "dashboard.enabled": true,
                    "agent.enabled": false
                }))),
                ..Default::default()
            },
        );
        let port = s.listen().await;
        let data = json_of(port, "/api/config").await;
        assert!(data["summary"]["core"].is_number());
        assert!(data["summary"]["experimental"].is_number());
        let entries = data["entries"].as_array().unwrap();
        for (key, tier, category) in [
            ("unityProjectPath", "core", "Core"),
            ("agent.enabled", "experimental", "Multi-Agent"),
        ] {
            assert!(
                entries
                    .iter()
                    .any(|e| e["key"] == key && e["tier"] == tier && e["category"] == category),
                "{key}: {entries:?}"
            );
        }
        s.stop().await;
    });
}

#[test]
fn masks_the_credentials_an_mcp_server_entry_carries_in_its_env() {
    case(async {
        let s = server();
        let pat = ["ghp_", &"a1".repeat(18)].concat();
        extended(
            &s,
            ExtendedServices {
                config_snapshot: Some(snapshot(json!({
                    "mcpServers": [{"name": "github", "command": "npx", "args": [],
                        "env": {"GITHUB_PERSONAL_ACCESS_TOKEN": pat}}]
                }))),
                ..Default::default()
            },
        );
        let port = s.listen().await;
        let reply = get(port, "/api/config").await;
        assert_eq!(reply.status, 200);
        assert!(reply.text().contains("github"));
        assert!(!reply.text().contains(&pat));
        s.stop().await;
    });
}

#[test]
fn returns_the_shared_boot_report_for_settings_surfaces() {
    use sb_values::common::capability_contract::*;
    case(async {
        let s = server();
        extended(
            &s,
            ExtendedServices {
                boot_report: Some(BootReport {
                    generated_at: "2026-03-19T00:00:00.000Z".to_owned(),
                    channel_type: "web".to_owned(),
                    stages: vec![BootStageReport {
                        id: BootStageId::Runtime,
                        label: "Runtime".to_owned(),
                        status: BootStageStatus::Ready,
                        detail: "Bootstrap completed.".to_owned(),
                        notices: None,
                    }],
                    capabilities: vec![CapabilityDescriptor {
                        id: "web-surface".to_owned(),
                        name: "Web Surface".to_owned(),
                        area: "Golden Path".to_owned(),
                        tier: CapabilityTier::Production,
                        status: CapabilityStatus::Active,
                        truth: CapabilityTruth::Wired,
                        detail: "Protected web surface.".to_owned(),
                        default_surface: true,
                    }],
                    golden_path: GoldenPath {
                        channels: vec!["web".to_owned(), "cli".to_owned()],
                        recommended_preset: "balanced",
                        protected_workflows: vec!["Strada-aware coding loop".to_owned()],
                    },
                    startup_notices: Vec::new(),
                }),
                ..Default::default()
            },
        );
        let port = s.listen().await;
        let data = json_of(port, "/api/system/boot").await;
        assert_eq!(data["bootReport"]["channelType"], "web");
        assert_eq!(
            data["bootReport"]["goldenPath"]["recommendedPreset"],
            "balanced"
        );
        s.stop().await;
    });
}

/// `POST path` refreshes the catalog the registered manager holds.
fn refreshes(path: &'static str, updated: u32) {
    case(async move {
        let s = server();
        let manager = Rc::new(Providers {
            catalog: Some(json!({"modelsUpdated": updated, "source": "litellm", "errors": []})),
            ..Default::default()
        });
        extended(
            &s,
            ExtendedServices {
                provider_manager: Some(manager.clone()),
                ..Default::default()
            },
        );
        let port = s.listen().await;
        let origin = headers(&[("Origin", &format!("http://localhost:{port}"))]);
        let reply = send(port, "POST", path, &origin, "").await;
        assert_eq!(reply.status, 200);
        assert_eq!(manager.refreshed.get(), 1);
        let data = reply.json();
        assert_eq!(data["success"], true);
        contains(
            &data["result"],
            &json!({"modelsUpdated": updated, "source": "litellm"}),
        );
        s.stop().await;
    });
}

#[test]
fn refreshes_the_shared_provider_catalog_instead_of_creating_a_temporary_service() {
    refreshes("/api/models/refresh", 4);
}

#[test]
fn refreshes_the_catalog_through_post_api_providers_models_refresh() {
    refreshes("/api/providers/models/refresh", 7);
}

#[test]
fn includes_catalog_freshness_metadata_on_providers_models() {
    case(async {
        let s = server();
        let entry = |models: &[&str]| {
            json!([{"name": "kimi", "label": "Kimi", "defaultModel": "kimi-for-coding",
                "configured": true, "models": models}])
        };
        extended(
            &s,
            ExtendedServices {
                provider_manager: Some(Rc::new(Providers {
                    available: entry(&["kimi-for-coding"]),
                    with_models: Some(entry(&["kimi-for-coding", "kimi-fast"])),
                    freshness: Some(|name| {
                        if name == "kimi" {
                            json!({"stale": false, "fetchedAt": 1_700_000_000_000_u64})
                        } else {
                            json!({"stale": true})
                        }
                    }),
                    ..Default::default()
                })),
                ..Default::default()
            },
        );
        let port = s.listen().await;
        let data = json_of(port, "/api/providers/models").await;
        contains(
            &data["providers"][0],
            &json!({"name": "kimi", "models": ["kimi-for-coding", "kimi-fast"], "stale": false,
                "fetchedAt": 1_700_000_000_000_u64}),
        );
        s.stop().await;
    });
}

#[derive(Default)]
struct Router(RefCell<Vec<(&'static str, f64, Option<String>)>>);

impl Router {
    fn asked(
        &self,
        what: &'static str,
        n: f64,
        key: Option<&str>,
        row: Value,
    ) -> Result<Vec<json::Value>, AppError> {
        self.0.borrow_mut().push((what, n, key.map(str::to_owned)));
        Ok(vec![js(&row)])
    }
}

impl DashboardProviderRouter for Router {
    fn get_recent_decisions(
        &self,
        n: f64,
        key: Option<&str>,
    ) -> Result<Vec<json::Value>, AppError> {
        self.asked(
            "decisions",
            n,
            key,
            json!({"provider": "kimi", "reason": "selected the planning-specialized worker",
                "task": {"type": "planning", "complexity": "complex", "criticality": "high"},
                "timestamp": 123}),
        )
    }
    fn get_recent_execution_traces(
        &self,
        n: f64,
        key: Option<&str>,
    ) -> Option<Result<Vec<json::Value>, AppError>> {
        Some(self.asked(
            "traces",
            n,
            key,
            json!({"provider": "gemini", "model": "gemini-2.5-pro", "role": "reviewer",
                "phase": "clarification-review", "source": "clarification-review",
                "timestamp": 456}),
        ))
    }
    fn get_recent_phase_outcomes(
        &self,
        n: f64,
        key: Option<&str>,
    ) -> Option<Result<Vec<json::Value>, AppError>> {
        Some(self.asked(
            "outcomes",
            n,
            key,
            json!({"provider": "reviewer", "model": "review-model", "role": "reviewer",
                "phase": "completion-review", "source": "completion-review",
                "status": "replanned", "timestamp": 789}),
        ))
    }
    fn get_phase_scoreboard(
        &self,
        n: f64,
        key: Option<&str>,
    ) -> Option<Result<Vec<json::Value>, AppError>> {
        Some(self.asked(
            "scores",
            n,
            key,
            json!({"provider": "reviewer", "role": "reviewer", "phase": "completion-review",
                "sampleSize": 3, "score": 0.82, "verifierCleanRate": 0.72}),
        ))
    }
    fn get_preset(&self) -> Result<String, AppError> {
        Ok("balanced".to_owned())
    }
    fn set_preset(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
}

fn learning(dir: &TempDir) -> LearningStorage {
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = LearningStorage::with_strada_home(db, dir.join("learning.db"), dir.path());
    storage.initialize().unwrap();
    storage
}

#[test]
fn returns_runtime_execution_traces_alongside_routing_decisions() {
    use sb_contracts::learning::types::{
        RuntimeArtifact, RuntimeArtifactKind, RuntimeArtifactOwnerScope, RuntimeArtifactState,
        RuntimeArtifactStats,
    };
    case(async {
        let s = server();
        let dir = TempDir::new("web3-artifacts-");
        let storage = learning(&dir);
        let artifact = |id: &str, state| RuntimeArtifact {
            id: id.into(),
            kind: RuntimeArtifactKind::Workflow,
            state,
            name: "Compile Fix Loop".into(),
            description: "Reusable compile-fix workflow.".into(),
            guidance: "Compile, fix, repeat.".into(),
            task_types: Vec::new(),
            task_patterns: Vec::new(),
            project_world_fingerprint: Some("unity:pooling".to_owned()),
            required_tool_names: Vec::new(),
            required_capabilities: Vec::new(),
            source_instinct_ids: Vec::new(),
            source_trajectory_ids: Vec::new(),
            stats: RuntimeArtifactStats::default(),
            shadow_activated_at: None,
            promoted_at: None,
            rejected_at: None,
            retired_at: None,
            last_state_reason: None,
            owner_scope: Some(RuntimeArtifactOwnerScope::Public),
            owner_user_id: None,
            source_evidence_at_close: None,
            created_at: 700.0,
            updated_at: 791.0,
        };
        storage
            .upsert_runtime_artifact(&artifact("artifact_1", RuntimeArtifactState::Active))
            .unwrap();
        let manager = Rc::new(RuntimeArtifactManager::new(storage.clone()));
        // What a run of "user-1" used is what that identity's activity lists.
        let used_by_user = |ids: Vec<String>| {
            manager.record_evaluation(&RuntimeArtifactEvaluationInput {
                artifact_ids: ids.clone(),
                exposed_artifact_ids: ids,
                presented_instinct_ids: Vec::new(),
                identity_key: Some("user-1".to_owned()),
                verdict: sb_contracts::learning::types::ArtifactEvaluationVerdict::Clean,
                blocker: false,
                reason: "clean".into(),
                failure_fingerprint: None,
            })
        };
        used_by_user(vec!["artifact_1".to_owned()]).unwrap();
        let router = Rc::new(Router::default());
        s.server.set_provider_router(router.clone());
        s.server.register_services(CoreServices {
            runtime_artifact_manager: Some(manager.clone()),
            project_scope_fingerprint: Some("unity:pooling".to_owned()),
            ..Default::default()
        });
        let port = s.listen().await;
        let data = json_of(port, "/api/agent-activity?chatId=chat-1&userId=user-1").await;
        let user = || Some("user-1".to_owned());
        for asked in [
            ("decisions", 20.0, user()),
            ("traces", 20.0, user()),
            ("outcomes", 20.0, user()),
            ("scores", 12.0, user()),
        ] {
            assert!(router.0.borrow().contains(&asked), "{asked:?}");
        }
        assert_eq!(data["preset"], "balanced");
        list_of(
            &data["execution"],
            &[
                json!({"provider": "gemini", "phase": "clarification-review",
                "source": "clarification-review"}),
            ],
        );
        list_of(&data["routing"], &[json!({"provider": "kimi"})]);
        assert_eq!(data["routing"][0]["task"]["type"], "planning");
        list_of(
            &data["outcomes"],
            &[
                json!({"provider": "reviewer", "model": "review-model", "role": "reviewer",
                "phase": "completion-review", "source": "completion-review",
                "status": "replanned"}),
            ],
        );
        list_of(
            &data["phaseScores"],
            &[
                json!({"provider": "reviewer", "phase": "completion-review", "score": 0.82,
                "verifierCleanRate": 0.72}),
            ],
        );
        list_of(
            &data["artifacts"],
            &[json!({"id": "artifact_1", "kind": "workflow", "state": "active"})],
        );
        // The listing asks for these states, and for no more than twelve.
        let more: Vec<String> = (2..=14).map(|n| format!("artifact_{n}")).collect();
        for (at, id) in more.iter().enumerate() {
            let state = match at {
                0 => RuntimeArtifactState::Shadow,
                1 => RuntimeArtifactState::Retired,
                2 => RuntimeArtifactState::Rejected,
                _ => RuntimeArtifactState::Active,
            };
            storage
                .upsert_runtime_artifact(&artifact(id, state))
                .unwrap();
        }
        // Newest last: the three other states are within the twelve.
        used_by_user(more.into_iter().rev().collect()).unwrap();
        let data = json_of(port, "/api/agent-activity?chatId=chat-1&userId=user-1").await;
        let listed = data["artifacts"].as_array().unwrap();
        assert_eq!(listed.len(), 12, "{listed:?}");
        for state in ["active", "shadow", "retired", "rejected"] {
            assert!(listed.iter().any(|a| a["state"] == state), "{state}");
        }
        s.stop().await;
    });
}

fn profiles(dir: &TempDir) -> Rc<sb_memory::memory::unified::user_profile_store::UserProfileStore> {
    let db = sb_sqlite::Db::spawn().unwrap();
    let handle = db.open(&dir.join("profiles.db")).unwrap();
    Rc::new(
        sb_memory::memory::unified::user_profile_store::UserProfileStore::new(db, handle).unwrap(),
    )
}

/// The calls of a user profile store.
#[derive(Default)]
struct Autonomy {
    asked: RefCell<Vec<String>>,
    set: RefCell<Vec<(String, bool, Option<f64>)>>,
}

impl sb_memory::memory::unified::user_profile_store::AutonomousModeStore for Autonomy {
    fn set_autonomous_mode(
        &self,
        chat_id: &str,
        enabled: bool,
        expires_at: Option<f64>,
    ) -> sb_memory::memory::unified::user_profile_store::SetFuture {
        self.set
            .borrow_mut()
            .push((chat_id.to_owned(), enabled, expires_at));
        Box::pin(std::future::ready(Ok(())))
    }
    fn is_autonomous_mode(
        &self,
        chat_id: &str,
    ) -> sb_memory::memory::unified::user_profile_store::StateFuture {
        self.asked.borrow_mut().push(chat_id.to_owned());
        Box::pin(std::future::ready(Ok(Default::default())))
    }
}

impl sb_web::dashboard::server_types::DashboardUserProfileStore for Autonomy {}

#[test]
fn resolves_provider_and_autonomy_settings_against_identity_aware_keys() {
    case(async {
        let s = server();
        let model = "accounts/fireworks/models/llama4-maverick-instruct-basic";
        let manager = Rc::new(Providers {
            available: json!([kimi(&["kimi-for-coding"])]),
            candidates: Some(json!([kimi(&["kimi-for-coding"])])),
            active: Some(
                json!({"provider": "kimi", "providerName": "kimi", "model": model,
                "isDefault": false, "selectionMode": "strada-preference-bias",
                "executionPolicyNote": "Strada remains the control plane."}),
            ),
            ..Default::default()
        });
        let store = Rc::new(Autonomy::default());
        extended(
            &s,
            ExtendedServices {
                provider_manager: Some(manager.clone()),
                user_profile_store: Some(store.clone()),
                ..Default::default()
            },
        );
        let port = s.listen().await;
        let active = json_of(
            port,
            "/api/providers/active?chatId=shared-chat&userId=user-42",
        )
        .await;
        assert!(
            manager
                .active_asked
                .borrow()
                .contains(&"user-42".to_owned())
        );
        list_of(
            &active["executionPool"],
            &[json!({"name": "kimi", "defaultModel": "kimi-for-coding"})],
        );

        let body = json!({"chatId": "shared-chat", "userId": "user-42", "provider": "kimi",
            "model": model});
        let switched = post_as(port, "/api/providers/switch", None, &body.to_string()).await;
        assert_eq!(switched.status, 200);
        assert_eq!(
            manager.preferences.borrow().as_slice(),
            [(
                "user-42".to_owned(),
                "kimi".to_owned(),
                Some(model.to_owned()),
                Some("strada-preference-bias".to_owned())
            )]
        );

        let path = "/api/user/autonomous?chatId=shared-chat&conversationId=thread-7";
        assert_eq!(get(port, path).await.status, 200);
        assert!(store.asked.borrow().contains(&"thread-7".to_owned()));
        let set = post_as(port, path, None, r#"{"enabled":true,"hours":2}"#).await;
        assert_eq!(set.status, 200);
        {
            let set = store.set.borrow();
            assert_eq!(set.len(), 1);
            assert_eq!((set[0].0.as_str(), set[0].1), ("thread-7", true));
            assert!(set[0].2.is_some());
        }
        s.stop().await;
    });
}

#[test]
fn hydrates_autonomous_defaults_for_identity_scoped_autonomous_lookups() {
    case(async {
        let s = server();
        let dir = TempDir::new("web3-profiles-");
        let store = profiles(&dir);
        extended(
            &s,
            ExtendedServices {
                config_snapshot: Some(snapshot(json!({
                    "autonomousDefaultEnabled": true,
                    "autonomousDefaultHours": 8
                }))),
                user_profile_store: Some(store.clone()),
                ..Default::default()
            },
        );
        let port = s.listen().await;
        let path = "/api/user/autonomous?chatId=shared-chat&conversationId=thread-11";
        assert_eq!(json_of(port, path).await["enabled"], true);
        assert!(store.is_autonomous_mode("thread-11").await.unwrap().enabled);
        store
            .set_autonomous_mode("thread-11", false, None)
            .await
            .unwrap();
        assert_eq!(json_of(port, path).await, json!({"enabled": false}));
        s.stop().await;
    });
}

// ─── /api/agent-metrics ──────────────────────────────────────────────────────

/// One recorded task.
struct Recorded {
    session: &'static str,
    kind: &'static str,
    status: &'static str,
    iterations: f64,
    started_at: f64,
}

impl Default for Recorded {
    fn default() -> Self {
        Recorded {
            session: "s",
            kind: "interactive",
            status: "success",
            iterations: 1.0,
            started_at: sb_rt::date_now(),
        }
    }
}

fn metrics_storage(dir: &TempDir, tasks: Vec<Recorded>) -> Rc<MetricsStorage> {
    use sb_records::metrics::metrics_types::{CompletionStatus, TaskMetric, TaskType};
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = MetricsStorage::new(db, dir.join("metrics.db")).with_strada_home(dir.path());
    storage.initialize().unwrap();
    for (at, task) in tasks.into_iter().enumerate() {
        storage
            .record_task_metric(&TaskMetric {
                id: format!("metric_{at}"),
                session_id: task.session.to_owned(),
                parent_task_id: None,
                task_type: match task.kind {
                    "interactive" => TaskType::Interactive,
                    "background" => TaskType::Background,
                    _ => TaskType::Subtask,
                },
                task_description: "a task".into(),
                completion_status: match task.status {
                    "success" => CompletionStatus::Success,
                    "failure" => CompletionStatus::Failure,
                    _ => CompletionStatus::Partial,
                },
                paor_iterations: task.iterations,
                tool_call_count: 1.0,
                instinct_ids: json::Value::Array(Vec::new()),
                instinct_count: 0.0,
                started_at: task.started_at,
                completed_at: task.started_at + 1.0,
                duration_ms: 1.0,
            })
            .unwrap();
    }
    Rc::new(storage)
}

fn with_metrics(s: &Server, storage: Rc<MetricsStorage>) {
    s.server.register_services(CoreServices {
        metrics_storage: Some(storage),
        ..Default::default()
    });
}

#[test]
fn agent_metrics_returns_the_aggregation_when_metrics_storage_is_registered() {
    case(async {
        let s = server();
        let dir = TempDir::new("web3-metrics-");
        // 42 tasks, 36 of them successes, 4.2 iterations each.
        let tasks = (0..42)
            .map(|at| Recorded {
                status: match at {
                    0..36 => "success",
                    36..39 => "failure",
                    _ => "partial",
                },
                iterations: 4.2,
                ..Default::default()
            })
            .collect();
        with_metrics(&s, metrics_storage(&dir, tasks));
        let port = s.listen().await;
        let reply = get(port, "/api/agent-metrics").await;
        assert_eq!(reply.status, 200);
        assert_eq!(reply.header("content-type"), Some("application/json"));
        let data = reply.json();
        assert_eq!(data["totalTasks"], 42);
        assert!((data["completionRate"].as_f64().unwrap() - 0.857).abs() < 0.001);
        assert!((data["avgIterations"].as_f64().unwrap() - 4.2).abs() < 1e-9);
        s.stop().await;
    });
}

#[test]
fn agent_metrics_returns_503_when_metrics_storage_is_not_registered() {
    case(async {
        let s = server();
        let port = s.listen().await;
        let reply = get(port, "/api/agent-metrics").await;
        assert_eq!(reply.status, 503);
        assert_eq!(reply.json()["error"], "Metrics not available");
        s.stop().await;
    });
}

/// What `/api/agent-metrics?query` counts of these tasks.
fn counted(query: &'static str, tasks: fn(f64) -> Vec<Recorded>, expected: u32) {
    case(async move {
        let s = server();
        let dir = TempDir::new("web3-metrics-");
        with_metrics(&s, metrics_storage(&dir, tasks(sb_rt::date_now())));
        let port = s.listen().await;
        let data = json_of(port, &format!("/api/agent-metrics?{query}")).await;
        assert_eq!(data["totalTasks"], expected);
        s.stop().await;
    });
}

#[test]
fn agent_metrics_passes_the_session_query_param_as_a_session_filter() {
    let tasks = |_| {
        ["abc", "other", "other"]
            .into_iter()
            .map(|session| Recorded {
                session,
                ..Default::default()
            })
            .collect()
    };
    counted("session=abc", tasks, 1);
}

#[test]
fn agent_metrics_passes_the_type_query_param_as_a_task_type_filter() {
    let tasks = |_| {
        ["interactive", "background", "subtask", "background"]
            .into_iter()
            .map(|kind| Recorded {
                kind,
                ..Default::default()
            })
            .collect()
    };
    counted("type=interactive", tasks, 1);
}

#[test]
fn agent_metrics_parses_the_since_shorthand_into_a_timestamp_filter() {
    // A day back from now: a second before it is out, five seconds after it is in.
    let tasks = |now: f64| {
        [now - 86_401_000.0, now - 86_395_000.0, now]
            .into_iter()
            .map(|started_at| Recorded {
                started_at,
                ..Default::default()
            })
            .collect()
    };
    counted("since=1d", tasks, 2);
}

fn instinct(id: &str, name: &str, kind: &'static str, status: &'static str) -> Instinct {
    Instinct {
        id: id.into(),
        name: name.into(),
        r#type: kind.into(),
        status: status.into(),
        confidence: 0.9,
        trigger_pattern: "pattern".into(),
        action: "action".into(),
        context_conditions: Vec::new(),
        stats: Default::default(),
        created_at: 1_710_000_000_000.0,
        updated_at: 1_710_000_000_000.0,
        evolved_to: None,
        source_trajectory_ids: Vec::new(),
        tags: Vec::new(),
        embedding: None,
        bayesian_alpha: None,
        bayesian_beta: None,
        cooling_started_at: None,
        cooling_failures: None,
        origin_session_id: None,
        origin_boot_count: None,
        cross_session_hit_count: None,
        migrated_at: None,
        factor_recency: None,
        factor_consistency: None,
        factor_scope_breadth: None,
        factor_user_validation: None,
        factor_cross_session: None,
        trust_level: None,
        seed: None,
        scope_type: None,
        user_id: None,
    }
}

#[test]
fn agent_metrics_includes_the_lifecycle_when_learning_storage_is_registered() {
    case(async {
        let s = server();
        let dir = TempDir::new("web3-lifecycle-");
        let metrics = metrics_storage(&dir, vec![Recorded::default()]);
        let storage = learning(&dir);
        for (at, status) in ["permanent", "active", "proposed", "deprecated"]
            .into_iter()
            .enumerate()
        {
            let one = instinct(&format!("instinct_{at}"), "one", "error_fix", status);
            storage.create_instinct(&one, None).unwrap();
        }
        storage
            .increment_weekly_counter(WeeklyEvent::Promoted)
            .unwrap();
        s.server.register_services(CoreServices {
            metrics_storage: Some(metrics),
            learning_storage: Some(Rc::new(storage)),
            ..Default::default()
        });
        let port = s.listen().await;
        let data = json_of(port, "/api/agent-metrics").await;
        assert!(data["lifecycle"].is_object(), "{data}");
        assert!(data["lifecycle"]["statusCounts"].is_object());
        assert!(data["lifecycle"]["weeklyTrends"].is_array());
        s.stop().await;
    });
}

#[test]
fn agent_metrics_omits_the_lifecycle_without_learning_storage() {
    case(async {
        let s = server();
        let dir = TempDir::new("web3-metrics-");
        with_metrics(&s, metrics_storage(&dir, Vec::new()));
        let port = s.listen().await;
        let data = json_of(port, "/api/agent-metrics").await;
        assert!(data.get("lifecycle").is_none());
        s.stop().await;
    });
}

// ─── /api/daemon ─────────────────────────────────────────────────────────────

/// An identity whose database holds these values.
fn identity(
    dir: &TempDir,
) -> Rc<std::cell::RefCell<sb_records::identity::identity_state::IdentityStateManager>> {
    use sb_records::identity::identity_state::IdentityStateManager;
    let path = dir.join("identity.db");
    let db = sb_sqlite::Db::spawn().unwrap();
    let open =
        || IdentityStateManager::new(db.clone(), path.clone(), None).with_strada_home(dir.path());
    let mut seed = open();
    seed.initialize().unwrap();
    seed.close().unwrap();
    let connection = db.open(&path).unwrap();
    db.with(&connection, |c| {
        sb_sqlite::exec(
            c,
            "UPDATE identity_state SET value = CASE key
               WHEN 'agent_uuid' THEN 'uuid-1234-5678-abcd'
               WHEN 'agent_name' THEN 'TestAgent'
               WHEN 'first_boot_ts' THEN '1700000000000'
               WHEN 'boot_count' THEN '5'
               WHEN 'cumulative_uptime_ms' THEN '3600000'
               WHEN 'last_activity_ts' THEN '1700001000000'
               WHEN 'total_messages' THEN '42'
               WHEN 'total_tasks' THEN '10'
               WHEN 'project_context' THEN '/test/project'
               ELSE 'true' END",
        )
    })
    .unwrap();
    db.close(&connection).unwrap();
    let mut manager = open();
    manager.initialize().unwrap();
    Rc::new(std::cell::RefCell::new(manager))
}

/// The heartbeat loop and a registry of these triggers.
fn running(triggers: Vec<Trigger>) -> (Daemon, DaemonWiring) {
    let daemon = Daemon::new();
    let wiring = DaemonWiring {
        heartbeat_loop: Some(daemon.context.heartbeat_loop.clone()),
        registry: Some(registry(triggers)),
        ..Default::default()
    };
    (daemon, wiring)
}

/// `GET /api/daemon` of a server wired by each of `wirings` in turn.
fn daemon_status(wirings: Vec<DaemonWiring>, check: impl FnOnce(Value) + 'static) {
    case(async move {
        let s = server();
        for wiring in wirings {
            s.server.set_daemon_context(wiring);
        }
        let port = s.listen().await;
        check(json_of(port, "/api/daemon").await);
        s.stop().await;
    });
}

#[test]
fn daemon_includes_the_identity_when_an_identity_manager_is_set() {
    let dir = TempDir::new("web3-identity-");
    let (_daemon, mut wiring) = running(Vec::new());
    wiring.identity_manager = Some(identity(&dir));
    daemon_status(vec![wiring], |data| {
        contains(
            &data["identity"],
            &json!({"agentName": "TestAgent", "agentUuid": "uuid-1234-5678-abcd",
                "bootCount": 5, "cumulativeUptimeMs": 3_600_000,
                "lastActivityTs": 1_700_001_000_000_u64, "firstBootTs": 1_700_000_000_000_u64,
                "totalMessages": 42, "totalTasks": 10, "cleanShutdown": true}),
        );
    });
}

#[test]
fn daemon_keeps_the_loop_and_registry_on_a_later_partial_set_daemon_context() {
    let dir = TempDir::new("web3-identity-");
    let (_daemon, wiring) = running(Vec::new());
    let second = DaemonWiring {
        identity_manager: Some(identity(&dir)),
        ..Default::default()
    };
    daemon_status(vec![wiring, second], |data| {
        assert_eq!(data["identity"]["agentName"], "TestAgent");
        assert!(data.get("triggerHistory").is_some());
        // The loop-backed answer, not the one of a server without a daemon.
        assert_eq!(data["configured"], true);
    });
}

#[test]
fn daemon_includes_the_capability_manifest_when_set() {
    let manifest = "## Agent Capabilities\nGoal decomposition, learning, etc.";
    let (_daemon, mut wiring) = running(Vec::new());
    wiring.capability_manifest = Some(manifest.to_owned());
    daemon_status(vec![wiring], move |data| {
        assert_eq!(data["capabilityManifest"], manifest);
    });
}

#[test]
fn daemon_includes_the_startup_notices_when_set() {
    let notices = [
        "Unavailable AI providers were skipped: gemini.",
        "Instinct embeddings disabled: learning continues with lexical matching only.",
    ];
    let (_daemon, mut wiring) = running(Vec::new());
    wiring.startup_notices = Some(notices.map(str::to_owned).to_vec());
    daemon_status(vec![wiring], move |data| {
        assert_eq!(data["startupNotices"], json!(notices));
    });
}

#[test]
fn daemon_includes_the_trigger_history_from_the_registry_metadata() {
    let (_daemon, wiring) = running(vec![
        Trigger {
            name: "daily-review",
            r#type: TriggerType::Cron,
            next_run: Some(1_773_187_200_000.0),
        },
        Trigger {
            name: "file-watcher",
            r#type: TriggerType::FileWatch,
            next_run: None,
        },
    ]);
    daemon_status(vec![wiring], |data| {
        let history = data["triggerHistory"].as_array().unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0]["triggerName"], "daily-review");
        assert_eq!(history[1]["triggerName"], "file-watcher");
    });
}

#[test]
fn daemon_returns_a_null_identity_without_an_identity_manager() {
    let (_daemon, wiring) = running(Vec::new());
    daemon_status(vec![wiring], |data| {
        assert_eq!(data.get("identity"), Some(&Value::Null));
    });
}

#[test]
fn daemon_returns_a_null_capability_manifest_when_not_set() {
    let (_daemon, wiring) = running(Vec::new());
    daemon_status(vec![wiring], |data| {
        assert_eq!(data.get("capabilityManifest"), Some(&Value::Null));
        assert_eq!(data["startupNotices"], json!([]));
    });
}

/// The status page holds each of `parts`.
fn page_holds(parts: &'static [&'static str]) {
    case(async move {
        let s = server();
        let port = s.listen().await;
        let html = get(port, "/").await.text();
        for part in parts {
            assert!(html.contains(part), "{part}");
        }
        s.stop().await;
    });
}

#[test]
fn dashboard_html_includes_the_identity_section_and_trigger_history_table() {
    page_holds(&["identity-panel", "trigger-history", "api/daemon"]);
}

// ─── /api/maintenance ────────────────────────────────────────────────────────

#[test]
fn maintenance_returns_defaults_without_a_memory_manager() {
    case(async {
        let s = server();
        let port = s.listen().await;
        let data = json_of(port, "/api/maintenance").await;
        assert_eq!(data["decay"]["enabled"], false);
        assert_eq!(data["pruning"]["retentionDays"], 30);
        s.stop().await;
    });
}

#[test]
fn maintenance_returns_the_decay_stats_of_the_memory_manager() {
    case(async {
        let s = server();
        s.server.register_services(CoreServices {
            memory_manager: Some(Rc::new(Memory(Sound))),
            ..Default::default()
        });
        let port = s.listen().await;
        let data = json_of(port, "/api/maintenance").await;
        let decay = &data["decay"];
        assert_eq!(decay["enabled"], true);
        assert_eq!(decay["tiers"]["working"]["entries"], 42);
        assert_eq!(decay["tiers"]["working"]["avgScore"], 0.65);
        assert_eq!(decay["tiers"]["ephemeral"]["atFloor"], 8);
        assert_eq!(decay["tiers"]["persistent"]["lambda"], 0.01);
        assert_eq!(
            decay["exemptDomains"],
            json!(["instinct", "analysis-cache"])
        );
        assert_eq!(decay["totalExempt"], 15);
        s.stop().await;
    });
}

#[test]
fn dashboard_html_includes_the_maintenance_section() {
    page_holds(&["maintenance-panel", "Maintenance", "api/maintenance"]);
}

// ─── /api/chain-resilience ───────────────────────────────────────────────────

#[test]
fn chain_resilience_returns_an_empty_list_without_learning_storage() {
    case(async {
        let s = server();
        let port = s.listen().await;
        let data = json_of(port, "/api/chain-resilience").await;
        assert_eq!(data["chains"], json!([]));
        assert_eq!(data["config"]["rollbackEnabled"], false);
        s.stop().await;
    });
}

/// `/api/chain-resilience` over one stored chain.
fn chain_of(
    name: &'static str,
    status: &'static str,
    action: Value,
    config: Option<sb_contracts::config::subsystem_config_types::ChainResilienceConfig>,
    updated_at: f64,
    check: impl FnOnce(Value) + 'static,
) {
    case(async move {
        let s = server();
        let dir = TempDir::new("web3-chains-");
        let storage = learning(&dir);
        let mut one = instinct("inst-1", name, "tool_chain", status);
        one.action = action.to_string().as_str().into();
        one.updated_at = updated_at;
        storage.create_instinct(&one, None).unwrap();
        s.server.register_services(CoreServices {
            learning_storage: Some(Rc::new(storage)),
            chain_resilience_config: config,
            ..Default::default()
        });
        let port = s.listen().await;
        check(json_of(port, "/api/chain-resilience").await);
        s.stop().await;
    });
}

#[test]
fn chain_resilience_returns_chains_with_v2_metadata() {
    let action = json!({"version": 2, "toolSequence": ["file_read", "file_write"], "steps": [
        {"stepId": "step_0", "toolName": "file_read", "dependsOn": [], "reversible": true},
        {"stepId": "step_1", "toolName": "file_write", "dependsOn": ["step_0"],
            "reversible": true, "compensatingAction": {"toolName": "file_delete",
            "inputMappings": {"path": "path"}}}
    ], "parameterMappings": [], "isFullyReversible": true, "successRate": 0.95,
    "occurrences": 10});
    let config = sb_contracts::config::subsystem_config_types::ChainResilienceConfig {
        rollback_enabled: true,
        parallel_enabled: true,
        max_parallel_branches: 4.0,
        compensation_timeout_ms: 30_000.0,
    };
    let at = 1_710_000_000_000.0;
    chain_of(
        "read_then_write",
        "active",
        action,
        Some(config),
        at,
        |data| {
            assert_eq!(data["chains"].as_array().unwrap().len(), 1);
            contains(
                &data["chains"][0],
                &json!({"name": "read_then_write", "steps": 2, "rollbackCapable": true,
                "parallelCapable": false, "successRate": 0.95, "occurrences": 10,
                "lastRun": 1_710_000_000_000_u64}),
            );
            contains(
                &data["config"],
                &json!({"rollbackEnabled": true, "parallelEnabled": true,
                "compensationTimeoutMs": 30000}),
            );
        },
    );
}

#[test]
fn chain_resilience_returns_v1_chains_as_non_reversible_and_sequential() {
    let action = json!({"toolSequence": ["file_read", "file_write"], "parameterMappings": [],
        "successRate": 0.80, "occurrences": 5});
    let at = 1_710_000_000_000.0;
    chain_of("legacy_chain", "permanent", action, None, at, |data| {
        assert_eq!(data["chains"].as_array().unwrap().len(), 1);
        contains(
            &data["chains"][0],
            &json!({"name": "legacy_chain", "rollbackCapable": false, "parallelCapable": false,
                "successRate": 0.80}),
        );
    });
}

#[test]
fn chain_resilience_detects_parallel_capable_chains_with_dag_branches() {
    let step = |id: &str, tool: &str, on: &[&str]| json!({"stepId": id, "toolName": tool, "dependsOn": on, "reversible": false});
    let action = json!({"version": 2,
    "toolSequence": ["fetch_data", "process_a", "process_b", "merge_results"],
    "steps": [
        step("step_0", "fetch_data", &[]),
        step("step_1", "process_a", &["step_0"]),
        step("step_2", "process_b", &[]),
        step("step_3", "merge_results", &["step_1", "step_2"])
    ], "parameterMappings": [], "isFullyReversible": false, "successRate": 0.90,
    "occurrences": 3});
    // The original's row has a null `updatedAt`, which the column refuses: the stored time
    // is one that has no JSON number.
    chain_of(
        "parallel_chain",
        "active",
        action,
        None,
        f64::INFINITY,
        |data| {
            assert_eq!(data["chains"].as_array().unwrap().len(), 1);
            assert_eq!(data["chains"][0]["parallelCapable"], true);
            assert_eq!(data["chains"][0].get("lastRun"), Some(&Value::Null));
        },
    );
}

#[test]
fn dashboard_html_includes_the_chain_resilience_section() {
    page_holds(&[
        "chain-resilience-panel",
        "Chain Resilience",
        "api/chain-resilience",
    ]);
}
