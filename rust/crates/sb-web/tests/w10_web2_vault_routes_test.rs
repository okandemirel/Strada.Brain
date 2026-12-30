//! `src/dashboard/server-vault-routes.test.ts` and `server-vault-routes.race.test.ts`.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
mod w10_web2_vault_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::TempDir;
use sb_contracts::AppError;
use sb_contracts::vault::vault_interface::{
    IVault, VaultCanvasStatus, VaultSyncResult, VaultUpdate,
};
use sb_contracts::vault::vault_registry::VaultInitStatus;
use sb_daemon::daemon::triggers::webhook_trigger::WebhookRateLimiter;
use sb_retrieval::vault::fts_query::VaultQueryError;
use sb_retrieval::vault::unity_project_vault::{UnityProjectVault, UnityVaultDeps};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_testkit::test_helpers::{create_fake_embedding, create_fake_vector_store};
use sb_web::dashboard::server_vault_routes::{
    WsBroadcaster, build_vault_retrieval_stats_snapshot, wire_vault_updates_to_ws,
};
use serde_json::{Value, json};
use w10_web2_vault_support::*;

const NOT_FOUND: u16 = 404;

// ─── fall-through & guards ───────────────────────────────────────────────────

#[test]
fn returns_false_for_non_vault_urls() {
    sb_rt::run(async {
        let routes = Routes::new(with_registry(&VaultRegistry::new()));
        let answer = routes.get("/api/metrics").await;
        assert!(!answer.handled);
        assert_eq!(answer.text, "");
    })
    .unwrap();
}

#[test]
fn returns_503_when_the_vault_registry_is_not_enabled() {
    sb_rt::run(async {
        let answer = Routes::new(context()).get("/api/vaults").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 503);
        assert_eq!(
            answer.json(),
            json!({"error": "vault subsystem not enabled"})
        );
    })
    .unwrap();
}

#[test]
fn returns_false_for_an_unknown_vault_sub_route() {
    sb_rt::run(async {
        let routes = Routes::new(with_registry(&VaultRegistry::new()));
        assert!(!routes.get("/api/vaults-unknown-thing").await.handled);
    })
    .unwrap();
}

// ─── GET /api/vaults ─────────────────────────────────────────────────────────

#[test]
fn lists_vaults_without_leaking_root_path() {
    sb_rt::run(async {
        let registry = VaultRegistry::new();
        let mut vault = sb_testkit::test_helpers::create_fake_vault();
        vault.root_path = "/Users/secret/project".to_owned();
        registry.register(Rc::new(vault), None).unwrap();
        let answer = Routes::new(with_registry(&registry)).get("/api/vaults").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 200);
        assert_eq!(
            answer.json(),
            json!({"items": [{"id": "unity:abc12345", "kind": "unity-project", "name": "Unity Project"}]})
        );
        assert!(!answer.text.contains("/Users/secret"));
    }).unwrap();
}

// ─── POST /api/vaults ────────────────────────────────────────────────────────

fn posting(registry: &VaultRegistry, factory: Option<Rc<Factory>>) -> Routes {
    let mut ctx = with_registry(registry);
    ctx.vault_factory = factory.map(|f| f as Rc<_>);
    Routes::new(ctx)
}

#[test]
fn returns_503_when_no_vault_factory_is_installed() {
    sb_rt::run(async {
        let routes = posting(&VaultRegistry::new(), None);
        let answer = routes
            .post("/api/vaults", &json!({"name": "X", "rootPath": "/tmp"}))
            .await;
        assert_eq!(answer.status, 503);
        assert!(
            answer.json()["error"]
                .as_str()
                .unwrap()
                .contains("VaultFactory not installed")
        );
    })
    .unwrap();
}

#[test]
fn rejects_a_bad_body_with_400() {
    sb_rt::run(async {
        let routes = posting(&VaultRegistry::new(), Some(Factory::fakes()));
        let cases = [
            (
                "slash in name",
                json!({"name": "a/b", "rootPath": "/tmp"}),
                "invalid name",
            ),
            (
                "empty name",
                json!({"name": "", "rootPath": "/tmp"}),
                "invalid name",
            ),
            (
                "name longer than 64 chars",
                json!({"name": "a".repeat(65), "rootPath": "/tmp"}),
                "invalid name",
            ),
            (
                "relative rootPath",
                json!({"name": "ok", "rootPath": "relative/path"}),
                "rootPath must be absolute",
            ),
            (
                "NUL byte in rootPath",
                json!({"name": "ok", "rootPath": "/tmp/x\u{0}y"}),
                "invalid rootPath",
            ),
            (
                "unknown kind",
                json!({"name": "ok", "rootPath": "/tmp", "kind": "weird"}),
                "invalid kind",
            ),
        ];
        for (label, body, error) in cases {
            let answer = routes.post("/api/vaults", &body).await;
            assert_eq!(answer.status, 400, "{label}");
            assert_eq!(answer.json(), json!({"error": error}), "{label}");
        }
    })
    .unwrap();
}

#[test]
fn rejects_a_nonexistent_absolute_directory_with_400() {
    sb_rt::run(async {
        let tmp = TempDir::new("vault-routes-test-");
        let routes = posting(&VaultRegistry::new(), Some(Factory::fakes()));
        let body = json!({"name": "ok", "rootPath": tmp.join("does-not-exist-xyz-007")});
        let answer = routes.post("/api/vaults", &body).await;
        assert_eq!(answer.status, 400);
        assert_eq!(answer.json(), json!({"error": "path does not exist"}));
    })
    .unwrap();
}

#[test]
fn registers_a_vault_with_201_then_rejects_a_duplicate_with_409() {
    sb_rt::run(async {
        let tmp = TempDir::new("vault-routes-test-");
        let registry = VaultRegistry::new();
        let inits = Rc::new(Cell::new(0));
        let counted = inits.clone();
        let factory = Factory::new(move |id, _| {
            let vault = fake_vault(&id);
            let counted = counted.clone();
            vault.init.mock_implementation(move |()| {
                counted.set(counted.get() + 1);
                Box::pin(std::future::ready(Ok(())))
            });
            Box::pin(std::future::ready(Ok(Rc::new(vault) as Rc<dyn IVault>)))
        });
        let routes = posting(&registry, Some(factory.clone()));
        let body = json!({"name": "My Vault", "rootPath": tmp.path(), "kind": "generic"});
        let answer = routes.post("/api/vaults", &body).await;
        assert_eq!(answer.status, 201);
        let (id, _, kind) = factory.calls.borrow()[0].clone();
        assert_eq!(
            answer.json(),
            json!({
                "id": id, "name": "My Vault", "kind": "unity-project",
                "status": "indexing", "symbolCount": 0,
            })
        );
        assert_eq!(kind, "generic");
        assert!(registry.get(&id).is_some());
        until("init", || inits.get() > 0).await;

        let second = routes.post("/api/vaults", &body).await;
        assert_eq!(second.status, 409);
        assert_eq!(second.json(), json!({"error": "vault already registered"}));
    })
    .unwrap();
}

// ─── CHN-14 (the race file) ──────────────────────────────────────────────────

#[test]
fn registers_one_vault_and_refuses_the_concurrent_duplicate() {
    sb_rt::run(async {
        let tmp = TempDir::new("vault-routes-race-");
        let registry = VaultRegistry::new();
        let gate = sb_rt::Task::<()>::pending();
        let waited = gate.clone();
        let factory = Factory::new(move |id, _| {
            let waited = waited.clone();
            Box::pin(async move {
                waited.await;
                Ok(Rc::new(fake_vault(&id)) as Rc<dyn IVault>)
            })
        });
        let routes = posting(&registry, Some(factory.clone()));
        let body = json!({"name": "V", "rootPath": tmp.path()}).to_string();
        let post = || {
            let (port, body) = (routes.port, body.clone());
            sb_rt::start(
                async move { Rc::new(send(port, "POST", "/api/vaults", &[], &body).await) },
            )
        };
        let (first, second) = (post(), post());
        // Either request can win the duplicate check.
        until("a refusal", || first.is_settled() || second.is_settled()).await;
        gate.settle(());
        let mut statuses = [first.await.status, second.await.status];
        statuses.sort_unstable();
        assert_eq!(statuses, [201, 409]);
        assert_eq!(factory.calls.borrow().len(), 1);
        assert_eq!(registry.registered().len(), 1);
    })
    .unwrap();
}

// ─── DELETE /api/vaults/:id ──────────────────────────────────────────────────

#[test]
fn returns_404_for_an_unknown_vault_id() {
    sb_rt::run(async {
        let routes = Routes::new(with_registry(&VaultRegistry::new()));
        let answer = routes.send("DELETE", "/api/vaults/nope", &[], "").await;
        assert_eq!(answer.status, NOT_FOUND);
        assert_eq!(answer.json(), json!({"error": "vault not found"}));
    })
    .unwrap();
}

#[test]
fn unregisters_and_disposes_the_vault() {
    sb_rt::run(async {
        let registry = VaultRegistry::new();
        let vault = Rc::new(sb_testkit::test_helpers::create_fake_vault());
        registry.register(vault.clone(), None).unwrap();
        let routes = Routes::new(with_registry(&registry));
        let answer = routes
            .send("DELETE", "/api/vaults/unity:abc12345", &[], "")
            .await;
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json(), json!({"ok": true, "id": "unity:abc12345"}));
        assert!(registry.get("unity:abc12345").is_none());
        assert!(vault.dispose.call_count() > 0);
    })
    .unwrap();
}

// ─── GET /api/vaults/:id/file ────────────────────────────────────────────────

fn filing() -> (Routes, Rc<sb_testkit::test_helpers::FakeVault>) {
    let registry = VaultRegistry::new();
    let vault = Rc::new(fake_vault("v1"));
    registry.register(vault.clone(), None).unwrap();
    (Routes::new(with_registry(&registry)), vault)
}

#[test]
fn rejects_an_unsafe_file_path_with_400_invalid_path() {
    sb_rt::run(async {
        let (routes, vault) = filing();
        let long = format!("/api/vaults/v1/file?path={}", "a".repeat(1025));
        let cases = [
            (
                "decoded parent traversal",
                "/api/vaults/v1/file?path=..%2Fx",
            ),
            ("absolute path", "/api/vaults/v1/file?path=%2Fabs"),
            (
                "double-encoded dots surviving decode",
                "/api/vaults/v1/file?path=a%252e%252eb",
            ),
            ("missing path param", "/api/vaults/v1/file"),
            ("path longer than 1024 chars", long.as_str()),
            (
                "URL-encoded null byte",
                "/api/vaults/v1/file?path=%2500evil.md",
            ),
        ];
        for (label, url) in cases {
            let answer = routes.get(url).await;
            assert!(answer.handled, "{label}");
            assert_eq!(answer.status, 400, "{label}");
            assert_eq!(answer.json(), json!({"error": "invalid path"}), "{label}");
        }
        assert_eq!(vault.read_file.call_count(), 0);
    })
    .unwrap();
}

#[test]
fn maps_a_read_file_rejection_to_400_invalid_path() {
    sb_rt::run(async {
        let (routes, vault) = filing();
        vault
            .read_file
            .mock_resolved_value_once(Err(AppError::new("boom")));
        let answer = routes.get("/api/vaults/v1/file?path=ok.md").await;
        assert_eq!(answer.status, 400);
        assert_eq!(answer.json(), json!({"error": "invalid path"}));
    })
    .unwrap();
}

#[test]
fn returns_the_file_body_on_the_happy_path() {
    sb_rt::run(async {
        let (routes, vault) = filing();
        let answer = routes.get("/api/vaults/v1/file?path=notes.md").await;
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json(), json!({"body": "body"}));
        assert_eq!(vault.read_file.calls(), ["notes.md"]);
    })
    .unwrap();
}

#[test]
fn refuses_the_credential_files_through_a_real_vault() {
    sb_rt::run(async {
        let tmp = TempDir::new("vault-routes-test-");
        let secret = "TOKEN-THAT-MUST-NOT-LEAVE";
        let denied = [
            ".npmrc",
            "id_rsa",
            "google-services.json",
            "Assets/Plugins/Android/keystore.properties",
        ];
        for rel in denied {
            let path = std::path::PathBuf::from(tmp.join(rel));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, secret).unwrap();
        }
        std::fs::create_dir(tmp.join(".git")).unwrap();
        std::fs::write(tmp.join(".git/HEAD"), secret).unwrap();
        std::fs::write(tmp.join("Readme.md"), "# readable").unwrap();
        let real: Rc<dyn IVault> = Rc::new(
            UnityProjectVault::new(UnityVaultDeps {
                id: "real".into(),
                root_path: tmp.path(),
                embedding: Rc::new(create_fake_embedding()),
                vector_store: Rc::new(create_fake_vector_store(None)),
                include_path: None,
                state_dir: None,
                db: sb_sqlite::Db::spawn().unwrap(),
                watch_backend: None,
            })
            .unwrap(),
        );
        let registry = VaultRegistry::new();
        registry.register(real.clone(), None).unwrap();
        let routes = Routes::new(with_registry(&registry));
        let read = async |rel: &str| {
            let encoded = rel.replace('/', "%2F");
            routes
                .get(&format!("/api/vaults/real/file?path={encoded}"))
                .await
        };
        // The case variant opens `.git/HEAD` where the file system folds case.
        for rel in denied.into_iter().chain([".GIT/HEAD"]) {
            let answer = read(rel).await;
            assert_eq!(answer.status, 400, "{rel}");
            assert!(!answer.text.contains(secret), "{rel}");
        }
        let ok = read("Readme.md").await;
        assert_eq!(ok.status, 200);
        assert_eq!(ok.json(), json!({"body": "# readable"}));
        real.dispose().await.unwrap();
    })
    .unwrap();
}

// ─── POST /api/vaults/:id/search ─────────────────────────────────────────────

#[test]
fn rejects_a_non_string_text_with_400() {
    sb_rt::run(async {
        let (routes, vault) = filing();
        let answer = routes
            .post("/api/vaults/v1/search", &json!({"text": 42}))
            .await;
        assert_eq!(answer.status, 400);
        assert_eq!(answer.json(), json!({"error": "invalid text"}));
        assert_eq!(vault.query.call_count(), 0);
    })
    .unwrap();
}

#[test]
fn surfaces_a_vault_query_error_as_400_with_its_message() {
    sb_rt::run(async {
        let (routes, vault) = filing();
        let error = VaultQueryError::new("Vault query is empty after sanitization", "empty_query");
        vault.query.mock_resolved_value_once(Err(error.into()));
        let answer = routes
            .post("/api/vaults/v1/search", &json!({"text": "***"}))
            .await;
        assert_eq!(answer.status, 400);
        assert_eq!(
            answer.json(),
            json!({"error": "Vault query is empty after sanitization"})
        );
    })
    .unwrap();
}

#[test]
fn returns_the_query_result_on_the_happy_path_with_default_top_k() {
    sb_rt::run(async {
        let (routes, vault) = filing();
        let answer = routes
            .post("/api/vaults/v1/search", &json!({"text": "hello world"}))
            .await;
        assert_eq!(answer.status, 200);
        assert_eq!(
            answer.json(),
            json!({"hits": [], "budgetUsed": 0, "truncated": false})
        );
        let query = &vault.query.calls()[0];
        assert_eq!(query.text.to_string_lossy(), "hello world");
        assert_eq!(query.top_k, Some(20.0));
    })
    .unwrap();
}

// ─── POST /api/vaults/:id/sync ───────────────────────────────────────────────

/// What a sync that resolves to `result` is answered with.
async fn synced(result: VaultSyncResult) -> Answer {
    let registry = VaultRegistry::new();
    let vault = fake_vault("v1");
    vault.sync.mock_resolved_value(Ok(result));
    registry.register(Rc::new(vault), None).unwrap();
    let routes = Routes::new(with_registry(&registry));
    routes.send("POST", "/api/vaults/v1/sync", &[], "").await
}

fn sync_result(
    changed: f64,
    failed: f64,
    duration_ms: f64,
    canvas: Option<(bool, Option<&str>)>,
) -> VaultSyncResult {
    VaultSyncResult {
        changed,
        failed,
        duration_ms,
        canvas: canvas.map(|(ok, error)| VaultCanvasStatus {
            ok,
            error: error.map(str::to_owned),
        }),
    }
}

#[test]
fn replaces_the_raw_canvas_error() {
    sb_rt::run(async {
        let raw = "/Users/secret/project failed";
        let answer = synced(sync_result(1.0, 0.0, 5.0, Some((false, Some(raw))))).await;
        assert_eq!(answer.status, 200);
        assert_eq!(
            answer.json(),
            json!({
                "changed": 1, "durationMs": 5, "failed": 0,
                "canvas": {"ok": false, "error": "canvas regeneration failed"},
            })
        );
        assert!(!answer.text.contains("/Users/secret"));
    })
    .unwrap();
}

#[test]
fn passes_a_successful_canvas_through_as_ok_true() {
    sb_rt::run(async {
        let answer = synced(sync_result(2.0, 0.0, 7.0, Some((true, Some("extra"))))).await;
        assert_eq!(
            answer.json(),
            json!({"changed": 2, "durationMs": 7, "failed": 0, "canvas": {"ok": true}})
        );
    })
    .unwrap();
}

#[test]
fn omits_canvas_entirely_when_sync_reports_none() {
    sb_rt::run(async {
        let answer = synced(sync_result(0.0, 0.0, 1.0, None)).await;
        assert_eq!(answer.text, r#"{"changed":0,"durationMs":1,"failed":0}"#);
    })
    .unwrap();
}

#[test]
fn passes_the_failed_count_through() {
    sb_rt::run(async {
        let answer = synced(sync_result(0.0, 3.0, 4.0, None)).await;
        assert_eq!(
            answer.json(),
            json!({"changed": 0, "failed": 3, "durationMs": 4})
        );
    })
    .unwrap();
}

// ─── the stats snapshot ──────────────────────────────────────────────────────

fn snapshot(hits: f64, misses: f64, stale: f64, now: f64) -> Value {
    let value = build_vault_retrieval_stats_snapshot(hits, misses, stale, now);
    serde_json::from_str(&sb_js::json::stringify(&value).unwrap()).unwrap()
}

#[test]
fn returns_0_hit_rate_for_a_zero_denominator() {
    assert_eq!(snapshot(0.0, 0.0, 0.0, 0.0)["fileRead"]["hitRatePct"], 0);
}

#[test]
fn computes_the_hit_rate_percentage() {
    assert_eq!(
        snapshot(3.0, 1.0, 0.0, 0.0)["fileRead"],
        json!({"hits": 3, "misses": 1, "stale": 0, "hitRatePct": 75})
    );
}

#[test]
fn rounds_the_hit_rate_to_two_decimals() {
    assert_eq!(
        snapshot(1.0, 2.0, 0.0, 0.0)["fileRead"]["hitRatePct"],
        33.33
    );
}

#[test]
fn reflects_the_injected_clock_in_the_timestamp() {
    // 2026-01-02T03:04:05.000Z
    let snap = snapshot(0.0, 0.0, 0.0, 1_767_323_045_000.0);
    assert_eq!(snap["timestamp"], "2026-01-02T03:04:05.000Z");
}

#[test]
fn backs_get_api_vaults_stats() {
    sb_rt::run(async {
        let routes = Routes::new(with_registry(&VaultRegistry::new()));
        let answer = routes.get("/api/vaults/stats").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 200);
        let body = answer.json();
        assert!(body["fileRead"]["hitRatePct"].is_number());
        assert!(body["timestamp"].is_string());
    })
    .unwrap();
}

// ─── wireVaultUpdatesToWs ────────────────────────────────────────────────────

type Listeners = Rc<RefCell<Vec<Rc<dyn Fn(VaultUpdate)>>>>;

/// A fake vault whose update listeners the test fires, and the count of removals.
fn vault_with_updates(id: &str) -> (Rc<dyn IVault>, Listeners, Rc<Cell<u32>>) {
    let vault = fake_vault(id);
    let (listeners, offs) = (Listeners::default(), Rc::new(Cell::new(0)));
    let (kept, counted) = (listeners.clone(), offs.clone());
    vault.on_update.mock_implementation(move |listener| {
        kept.borrow_mut().push(listener.clone());
        let counted = counted.clone();
        Ok(Rc::new(move || counted.set(counted.get() + 1)) as Rc<dyn Fn()>)
    });
    (Rc::new(vault), listeners, offs)
}

fn emit(listeners: &Listeners, id: &str, path: Option<&str>) {
    for listener in listeners.borrow().iter() {
        listener(VaultUpdate {
            vault_id: id.to_owned(),
            changed_paths: path.into_iter().map(str::to_owned).collect(),
        });
    }
}

#[derive(Default)]
struct Messages {
    all: RefCell<Vec<String>>,
    gone: bool,
}

impl WsBroadcaster for Messages {
    fn broadcast(&self, msg: &str) -> Result<(), AppError> {
        if self.gone {
            return Err(AppError::new("client gone"));
        }
        self.all.borrow_mut().push(msg.to_owned());
        Ok(())
    }
}

#[test]
fn broadcasts_vault_update_messages_for_registered_vaults() {
    let registry = VaultRegistry::new();
    let (vault, listeners, _) = vault_with_updates("v1");
    registry.register(vault, None).unwrap();
    let wss = Rc::new(Messages::default());
    let _cleanup = wire_vault_updates_to_ws(&registry, wss.clone()).unwrap();
    emit(&listeners, "v1", Some("a.md"));
    assert_eq!(
        *wss.all.borrow(),
        [r#"{"type":"vault:update","payload":{"vaultId":"v1","changedPaths":["a.md"]}}"#]
    );
}

#[test]
fn swallows_broadcaster_throws() {
    let registry = VaultRegistry::new();
    let (vault, listeners, _) = vault_with_updates("v1");
    registry.register(vault, None).unwrap();
    let wss = Rc::new(Messages {
        gone: true,
        ..Messages::default()
    });
    let _cleanup = wire_vault_updates_to_ws(&registry, wss).unwrap();
    emit(&listeners, "v1", None);
}

#[test]
fn attaches_to_vaults_registered_after_wiring() {
    let registry = VaultRegistry::new();
    let wss = Rc::new(Messages::default());
    let _cleanup = wire_vault_updates_to_ws(&registry, wss.clone()).unwrap();
    let (vault, listeners, _) = vault_with_updates("late");
    registry.register(vault, None).unwrap();
    emit(&listeners, "late", Some("x.cs"));
    let all = wss.all.borrow();
    assert_eq!(all.len(), 1);
    let message: Value = serde_json::from_str(&all[0]).unwrap();
    assert_eq!(message["type"], "vault:update");
}

#[test]
fn detaches_all_listeners_via_the_returned_cleanup() {
    let registry = VaultRegistry::new();
    let (vault, _, offs) = vault_with_updates("v1");
    registry.register(vault, None).unwrap();
    let cleanup = wire_vault_updates_to_ws(&registry, Rc::new(Messages::default())).unwrap();
    assert_eq!(offs.get(), 0);
    cleanup();
    assert_eq!(offs.get(), 1);
}

// ─── search rate limiting ────────────────────────────────────────────────────

/// A fresh 2-per-10s limiter, so tests never share a bucket.
fn limited() -> Routes {
    let registry = VaultRegistry::new();
    registry.register(Rc::new(fake_vault("x")), None).unwrap();
    let mut ctx = with_registry(&registry);
    ctx.vault_search_rate_limiter = Some(Rc::new(WebhookRateLimiter::new(2.0, 10_000.0)));
    Routes::new(ctx)
}

async fn search(routes: &Routes, source: &str) -> Answer {
    routes
        .send(
            "POST",
            "/api/vaults/x/search",
            &[("x-test-source", source)],
            r#"{"text":"hi"}"#,
        )
        .await
}

#[test]
fn returns_429_once_the_per_source_limit_is_exhausted() {
    sb_rt::run(async {
        let routes = limited();
        for _ in 0..2 {
            let answer = search(&routes, "127.0.0.1").await;
            assert!(answer.handled);
            assert_eq!(answer.status, 200);
        }
        let answer = search(&routes, "127.0.0.1").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 429);
        assert!(answer.text.contains("rate limit exceeded"));
    })
    .unwrap();
}

#[test]
fn isolates_limits_per_source_address() {
    sb_rt::run(async {
        let routes = limited();
        for _ in 0..2 {
            assert_eq!(search(&routes, "127.0.0.1").await.status, 200);
        }
        let answer = search(&routes, "10.0.0.9").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 200);
    })
    .unwrap();
}

// ─── vault init failure surfacing ────────────────────────────────────────────

/// A registry behind the routes, and a factory whose vault's `init` the test settles.
struct InitHarness {
    registry: VaultRegistry,
    tmp: TempDir,
    init: sb_rt::Task<Result<(), AppError>>,
    factory: Rc<Factory>,
    routes: Routes,
}

impl InitHarness {
    fn new() -> Self {
        let registry = VaultRegistry::new();
        let init = sb_rt::Task::<Result<(), AppError>>::pending();
        let held = init.clone();
        let factory = Factory::new(move |id, root| {
            let mut vault = fake_vault(&id);
            vault.root_path = root;
            let held = held.clone();
            vault.init.mock_implementation(move |()| {
                let held = held.clone();
                Box::pin(async move { held.await })
            });
            Box::pin(std::future::ready(Ok(Rc::new(vault) as Rc<dyn IVault>)))
        });
        let routes = posting(&registry, Some(factory.clone()));
        InitHarness {
            registry,
            tmp: TempDir::new("vault-routes-test-"),
            init,
            factory,
            routes,
        }
    }

    /// The answer, the id and the root the factory was given.
    async fn post(&self) -> (Answer, String, String) {
        let body = json!({"name": "Init Vault", "rootPath": self.tmp.path(), "kind": "generic"});
        let answer = self.routes.post("/api/vaults", &body).await;
        assert!(answer.handled);
        let (id, root, _) = self.factory.calls.borrow()[0].clone();
        (answer, id, root)
    }

    async fn stats(&self, id: &str) -> Value {
        let answer = self.routes.get(&format!("/api/vaults/{id}/stats")).await;
        assert!(answer.handled);
        assert_eq!(answer.status, 200);
        answer.json()
    }

    async fn reaches(&self, id: &str, status: VaultInitStatus) {
        until("the init state", || {
            self.registry.init_state(id).map(|s| s.status) == Some(status)
        })
        .await;
    }
}

#[test]
fn reports_status_indexing_in_stats_while_init_is_unresolved() {
    sb_rt::run(async {
        let h = InitHarness::new();
        let (answer, id, _) = h.post().await;
        assert_eq!(answer.status, 201);
        assert_eq!(answer.json()["status"], "indexing");
        assert_eq!(
            h.stats(&id).await,
            json!({
                "fileCount": 1, "symbolCount": 3, "chunkCount": 2, "lastIndexedAt": 123,
                "dbBytes": 10, "status": "indexing",
            })
        );
    })
    .unwrap();
}

#[test]
fn reports_status_error_with_a_redacted_capped_message_when_init_rejects() {
    sb_rt::run(async {
        let h = InitHarness::new();
        let (_, id, root) = h.post().await;
        // Well past the 200-unit cap.
        h.init.settle(Err(AppError::new(format!(
            "embedding provider down at {root}/db {}",
            "x".repeat(300)
        ))));
        h.reaches(&id, VaultInitStatus::Error).await;
        let stats = h.stats(&id).await;
        assert_eq!(stats["status"], "error");
        let message = stats["error"].as_str().unwrap();
        assert!(!message.contains(&root));
        assert!(message.contains("<vault>"));
        assert_eq!(sb_js::len16(message), 200);
    })
    .unwrap();
}

#[test]
fn reports_status_ready_with_no_error_field_once_init_resolves() {
    sb_rt::run(async {
        let h = InitHarness::new();
        let (_, id, _) = h.post().await;
        h.init.settle(Ok(()));
        h.reaches(&id, VaultInitStatus::Ready).await;
        let stats = h.stats(&id).await;
        assert_eq!(stats["status"], "ready");
        assert!(stats.get("error").is_none());
    })
    .unwrap();
}

#[test]
fn back_compat_a_directly_registered_vault_has_no_status_key_in_stats() {
    sb_rt::run(async {
        let (routes, _) = filing();
        let answer = routes.get("/api/vaults/v1/stats").await;
        assert!(answer.handled);
        assert_eq!(
            answer.json(),
            json!({"fileCount": 1, "symbolCount": 3, "chunkCount": 2, "lastIndexedAt": 123, "dbBytes": 10})
        );
    }).unwrap();
}

#[test]
fn unregister_clears_the_init_state_so_a_reused_id_has_no_stale_error() {
    sb_rt::run(async {
        let h = InitHarness::new();
        let (_, id, root) = h.post().await;
        h.init
            .settle(Err(AppError::new(format!("init exploded at {root}"))));
        h.reaches(&id, VaultInitStatus::Error).await;
        let deleted = h
            .routes
            .send(
                "DELETE",
                &format!("/api/vaults/{}", id.replace(':', "%3A")),
                &[],
                "",
            )
            .await;
        assert_eq!(deleted.status, 200);
        assert!(h.registry.init_state(&id).is_none());
        // A vault of the same id registered directly must not carry the old status.
        h.registry.register(Rc::new(fake_vault(&id)), None).unwrap();
        let stats = h.stats(&id).await;
        assert!(stats.get("status").is_none());
        assert!(stats.get("error").is_none());
    })
    .unwrap();
}
