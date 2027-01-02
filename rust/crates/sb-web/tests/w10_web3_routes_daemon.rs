//! `src/dashboard/server-daemon-routes.test.ts`. The approval queue and the daemon storage are
//! the real ones, on a file of the test's own; what the original reads off a mocked queue's
//! calls is read off the stored approval. The original's "schedule" trigger type is none the
//! port's type can hold: "cron" stands for it, and "failure" for its "error" fire result.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web3_routes_support;

use std::cell::Cell;
use std::rc::Rc;

use common::TempDir;
use sb_budget::daemon::budget::budget_tracker::BudgetUsage;
use sb_contracts::config::subsystem_config_types::DaemonBudgetScope;
use sb_contracts::core::auto_updater::UpdateCheckResult;
use sb_contracts::daemon::daemon_types::{ITrigger, TriggerMetadata, TriggerState, TriggerType};
use sb_contracts::daemon::reporting::notification_types::TriggerFireResult;
use sb_contracts::traits::UpdateControl;
use sb_contracts::{AppError, LocalFuture};
use sb_daemon::daemon::deployment::deployment_types::ReadinessResult;
use sb_daemon::daemon::heartbeat_loop::{DaemonStatus, TriggerFireOutcome};
use sb_daemon::daemon::propose_deployment::DeployProposalOutcome;
use sb_daemon::daemon::resilience::circuit_breaker::CircuitBreaker;
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::deploy_trigger::DeployTrigger;
use sb_js::JsString;
use sb_js::json::{Object, Value as Json};
use sb_records::daemon::daemon_storage::{DaemonStorage, TriggerFireInsert};
use sb_web::daemon::daemon_cli::DaemonHeartbeat;
use sb_web::dashboard::server_daemon_routes::handle_daemon_routes;
use sb_web::dashboard::server_types::RouteContext;
use serde_json::{Value, json};
use w10_web3_routes_support::*;

fn routes(ctx: RouteContext) -> Routes {
    Routes::new(handle_daemon_routes, ctx)
}

async fn post(routes: &Routes, url: &str) -> Answer {
    routes.send("POST", url, &[], "").await
}

struct Store {
    storage: Rc<DaemonStorage>,
    _dir: TempDir,
}

fn store() -> Store {
    let dir = TempDir::new("strada-daemon-routes");
    let storage = Rc::new(DaemonStorage::new(
        sb_sqlite::Db::spawn().unwrap(),
        dir.join("daemon.db"),
    ));
    storage.initialize().unwrap();
    Store { storage, _dir: dir }
}

/// A queue with one request in it, open for `minutes`.
struct Queued {
    queue: Rc<ApprovalQueue>,
    id: String,
    _store: Store,
}

fn queued(minutes: f64) -> Queued {
    let store = store();
    let queue = Rc::new(ApprovalQueue::new(store.storage.clone(), minutes, None));
    let id = queue
        .enqueue("shell_exec", &Object::new(), Some("cron"), None)
        .unwrap()
        .id;
    Queued {
        queue,
        id,
        _store: store,
    }
}

impl Queued {
    fn routes(&self) -> Routes {
        let mut ctx = context();
        ctx.daemon_approval_queue = Some(self.queue.clone());
        routes(ctx)
    }

    fn url(&self, action: &str) -> String {
        format!("/api/daemon/approvals/{}/{action}", self.id)
    }

    /// The stored status and who decided.
    fn stored(&self) -> (&'static str, Option<String>) {
        let entry = self.queue.get_by_id(&self.id).unwrap().unwrap();
        (entry.status.as_str(), entry.decided_by)
    }
}

#[derive(Default)]
struct Loop {
    running: bool,
    started: Cell<usize>,
    stopped: Cell<usize>,
}

impl DaemonHeartbeat for Loop {
    fn is_running(&self) -> bool {
        self.running
    }
    fn start(&self) -> Result<(), AppError> {
        self.started.set(self.started.get() + 1);
        Ok(())
    }
    fn stop(&self) -> Result<(), AppError> {
        self.stopped.set(self.stopped.get() + 1);
        Ok(())
    }
    fn get_daemon_status(&self) -> Result<DaemonStatus, AppError> {
        Ok(DaemonStatus {
            running: true,
            interval_ms: 60_000.0,
            trigger_count: 1.0,
            last_tick: None,
            budget_usage: BudgetUsage {
                used_usd: 1.5,
                limit_usd: Some(10.0),
                pct: 15.0,
                scope: DaemonBudgetScope::Daemon,
            },
        })
    }
    fn get_circuit_breaker(&self, _: &sb_js::JsString) -> Option<Rc<CircuitBreaker>> {
        None
    }
    fn fire_now(&self, _: &sb_js::JsString) -> Result<TriggerFireOutcome, AppError> {
        Err(AppError::new("not asked"))
    }
    fn propose_deployment(
        &self,
        _: Option<&DeployTrigger>,
        _: ReadinessResult,
    ) -> Result<DeployProposalOutcome, AppError> {
        Err(AppError::new("not asked"))
    }
}

struct Trigger {
    name: &'static str,
    kind: TriggerType,
    state: TriggerState,
    next_run: Option<f64>,
}

impl ITrigger for Trigger {
    fn metadata(&self) -> TriggerMetadata {
        TriggerMetadata {
            name: self.name.to_owned(),
            description: JsString::from(""),
            r#type: self.kind,
            cooldown_seconds: None,
        }
    }
    fn should_fire(&self, _: f64) -> Result<bool, AppError> {
        Ok(false)
    }
    fn on_fired(&self, _: f64) -> Result<(), AppError> {
        Ok(())
    }
    fn get_next_run(&self) -> Result<Option<f64>, AppError> {
        Ok(self.next_run)
    }
    fn get_state(&self) -> TriggerState {
        self.state
    }
}

fn registry(
    name: &'static str,
    kind: TriggerType,
    state: TriggerState,
    next_run: Option<f64>,
) -> Rc<TriggerRegistry> {
    let registry = TriggerRegistry::new();
    registry
        .register(Rc::new(Trigger {
            name,
            kind,
            state,
            next_run,
        }))
        .unwrap();
    Rc::new(registry)
}

// ─── fall-through ────────────────────────────────────────────────────────────

#[test]
fn an_unknown_url_is_not_handled() {
    run(async {
        let answer = routes(context()).get("/api/unknown-xyz").await;
        assert!(!answer.handled);
        assert_eq!(answer.text, "");
    });
}

#[test]
fn the_vaults_url_is_not_handled() {
    run(async {
        assert!(!routes(context()).get("/api/vaults").await.handled);
    });
}

// ─── approvals ───────────────────────────────────────────────────────────────

#[test]
fn an_approval_without_a_queue_is_503() {
    run(async {
        let answer = post(&routes(context()), "/api/daemon/approvals/abc/approve").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 503);
        assert_eq!(answer.json()["error"], "Daemon not active");
    });
}

#[test]
fn an_unknown_approval_id_is_404() {
    run(async {
        let queued = queued(30.0);
        let answer = post(&queued.routes(), "/api/daemon/approvals/missing-id/approve").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 404);
        assert_eq!(answer.json()["error"], "Approval not found");
        assert_eq!(queued.stored(), ("pending", None));
    });
}

#[test]
fn approves_an_existing_entry() {
    run(async {
        let queued = queued(30.0);
        let answer = post(&queued.routes(), &queued.url("approve")).await;
        assert!(answer.handled);
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json(), json!({"status": "approved"}));
        // "dashboard" is a transport, not a decider.
        assert_eq!(queued.stored(), ("approved", None));
    });
}

#[test]
fn a_decision_that_did_not_land_is_409_naming_the_status() {
    run(async {
        // Open for no time at all: still fetchable by id, and past its deadline.
        let queued = queued(0.0);
        let answer = post(&queued.routes(), &queued.url("approve")).await;
        assert!(answer.handled);
        assert_eq!(answer.status, 409);
        assert!(answer.json()["error"].as_str().unwrap().contains("expired"));
    });
}

#[test]
fn denies_an_existing_entry() {
    run(async {
        let queued = queued(30.0);
        let answer = post(&queued.routes(), &queued.url("deny")).await;
        assert!(answer.handled);
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json(), json!({"status": "denied"}));
        assert_eq!(queued.stored(), ("denied", None));
    });
}

#[test]
fn an_approval_url_without_an_action_is_404() {
    run(async {
        let queued = queued(30.0);
        let url = format!("/api/daemon/approvals/{}", queued.id);
        let answer = post(&queued.routes(), &url).await;
        assert!(answer.handled);
        assert_eq!(answer.status, 404);
    });
}

// ─── start and stop ──────────────────────────────────────────────────────────

fn with_loop(running: bool) -> (Routes, Rc<Loop>) {
    let heartbeat = Rc::new(Loop {
        running,
        ..Loop::default()
    });
    let mut ctx = context();
    ctx.daemon_heartbeat_loop = Some(heartbeat.clone());
    (routes(ctx), heartbeat)
}

#[test]
fn a_start_without_a_daemon_is_503() {
    run(async {
        let answer = post(&routes(context()), "/api/daemon/start").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 503);
    });
}

#[test]
fn starts_a_stopped_daemon() {
    run(async {
        let (routes, heartbeat) = with_loop(false);
        let answer = post(&routes, "/api/daemon/start").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json(), json!({"status": "started"}));
        assert_eq!(heartbeat.started.get(), 1);
    });
}

#[test]
fn a_running_daemon_is_already_running() {
    run(async {
        let (routes, heartbeat) = with_loop(true);
        let answer = post(&routes, "/api/daemon/start").await;
        assert!(answer.handled);
        assert_eq!(answer.json(), json!({"status": "already_running"}));
        assert_eq!(heartbeat.started.get(), 0);
    });
}

#[test]
fn stops_a_running_daemon() {
    run(async {
        let (routes, heartbeat) = with_loop(true);
        let answer = post(&routes, "/api/daemon/stop").await;
        assert!(answer.handled);
        assert_eq!(answer.json(), json!({"status": "stopped"}));
        assert_eq!(heartbeat.stopped.get(), 1);
    });
}

#[test]
fn a_stopped_daemon_is_already_stopped() {
    run(async {
        let (routes, heartbeat) = with_loop(false);
        let answer = post(&routes, "/api/daemon/stop").await;
        assert!(answer.handled);
        assert_eq!(answer.json(), json!({"status": "already_stopped"}));
        assert_eq!(heartbeat.stopped.get(), 0);
    });
}

// ─── GET /api/daemon ─────────────────────────────────────────────────────────

#[test]
fn a_daemon_that_is_not_there_is_not_configured() {
    run(async {
        let answer = routes(context()).get("/api/daemon").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 200);
        let body = answer.json();
        assert_eq!(body["running"], false);
        assert_eq!(body["configured"], false);
        assert_eq!(body["triggers"], json!([]));
        assert_eq!(body["approvalQueue"], json!([]));
    });
}

#[test]
fn a_configured_daemon_answers_its_triggers_and_queue() {
    run(async {
        let store = store();
        let mut ctx = context();
        ctx.daemon_heartbeat_loop = Some(Rc::new(Loop {
            running: true,
            ..Loop::default()
        }));
        ctx.daemon_approval_queue = Some(Rc::new(ApprovalQueue::new(
            store.storage.clone(),
            30.0,
            None,
        )));
        // 2026-01-01T00:00:00Z.
        ctx.daemon_registry = Some(registry(
            "test-trigger",
            TriggerType::Cron,
            TriggerState::Active,
            Some(1_767_225_600_000.0),
        ));
        let answer = routes(ctx).get("/api/daemon").await;
        assert!(answer.handled);
        let body = answer.json();
        assert_eq!(body["configured"], true);
        assert_eq!(body["running"], true);
        let triggers = body["triggers"].as_array().unwrap();
        assert_eq!(triggers.len(), 1);
        assert_eq!(triggers[0]["name"], "test-trigger");
        assert_eq!(triggers[0]["type"], "cron");
        assert_eq!(triggers[0]["nextRun"], "2026-01-01T00:00:00.000Z");
    });
}

// ─── GET /api/triggers ───────────────────────────────────────────────────────

async fn triggers(registry: Option<Rc<TriggerRegistry>>) -> Value {
    let mut ctx = context();
    ctx.daemon_registry = registry;
    let answer = routes(ctx).get("/api/triggers").await;
    assert!(answer.handled);
    answer.json()
}

#[test]
fn the_trigger_list_is_empty_without_a_registry() {
    run(async {
        assert_eq!(triggers(None).await, json!({"triggers": []}));
    });
}

#[test]
fn a_trigger_has_its_state_and_next_run() {
    run(async {
        let registry = registry(
            "webhook-1",
            TriggerType::Webhook,
            TriggerState::Active,
            None,
        );
        let body = triggers(Some(registry)).await;
        let list = body["triggers"].as_array().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["name"], "webhook-1");
        assert_eq!(list[0]["enabled"], true);
        assert_eq!(list[0]["nextRun"], Value::Null);
    });
}

#[test]
fn a_disabled_trigger_is_not_enabled() {
    run(async {
        let registry = registry("t1", TriggerType::Cron, TriggerState::Disabled, None);
        let body = triggers(Some(registry)).await;
        assert_eq!(body["triggers"][0]["enabled"], false);
    });
}

// ─── POST /api/update ────────────────────────────────────────────────────────

struct Updater {
    latest: &'static str,
    held_back: Option<&'static str>,
    available: bool,
    calls: Cell<usize>,
}

impl Updater {
    fn new(latest: &'static str, held_back: Option<&'static str>, available: bool) -> Rc<Self> {
        Rc::new(Updater {
            latest,
            held_back,
            available,
            calls: Cell::new(0),
        })
    }
}

impl UpdateControl for Updater {
    fn request_immediate_check<'a, 'b>(
        &'a self,
    ) -> LocalFuture<'b, Result<UpdateCheckResult, AppError>>
    where
        'a: 'b,
        Self: 'b,
    {
        self.calls.set(self.calls.get() + 1);
        Box::pin(std::future::ready(Ok(UpdateCheckResult {
            available: self.available,
            current_version: "4.2.300".to_owned(),
            latest_version: Some(Json::from(self.latest)),
            latest_revision: None,
            held_back: self.held_back.map(str::to_owned),
            error: None,
        })))
    }
}

fn with_updater(updater: Rc<Updater>, checked_ago_ms: Option<f64>) -> Routes {
    let mut ctx = context();
    ctx.auto_updater = Some(updater);
    if let Some(ago) = checked_ago_ms {
        ctx.last_update_check_ms.set(sb_rt::date_now() - ago);
    }
    routes(ctx)
}

#[test]
fn an_update_check_without_an_updater_is_503() {
    run(async {
        let answer = post(&routes(context()), "/api/update").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 503);
    });
}

#[test]
fn a_second_update_check_within_60_seconds_is_429() {
    run(async {
        let updater = Updater::new("4.2.300", None, false);
        let answer = post(
            &with_updater(updater.clone(), Some(10_000.0)),
            "/api/update",
        )
        .await;
        assert!(answer.handled);
        assert_eq!(answer.status, 429);
        assert_eq!(updater.calls.get(), 0);
    });
}

#[test]
fn an_update_check_with_nothing_new_is_up_to_date() {
    run(async {
        let updater = Updater::new("4.2.300", None, false);
        let answer = post(&with_updater(updater.clone(), None), "/api/update").await;
        assert_eq!(updater.calls.get(), 1);
        assert_eq!(answer.json()["status"], "up_to_date");
    });
}

#[test]
fn a_held_back_update_says_held_back() {
    run(async {
        let held = "Auto-update held back: 5836de78 failed at npm run build 2 h ago — Command timed out after 900 s";
        let updater = Updater::new("4.2.301", Some(held), true);
        let answer = post(&with_updater(updater, None), "/api/update").await;
        let body = answer.json();
        assert_eq!(body["status"], "held_back");
        assert_eq!(body["detail"], held);
    });
}

// ─── trigger history ─────────────────────────────────────────────────────────

/// `buildTriggerHistory` as GET /api/daemon hands it out, for one registered trigger.
async fn history(
    name: &'static str,
    kind: TriggerType,
    storage: Option<Rc<DaemonStorage>>,
) -> Value {
    let mut ctx = context();
    ctx.daemon_heartbeat_loop = Some(Rc::new(Loop::default()));
    ctx.daemon_registry = Some(registry(name, kind, TriggerState::Active, None));
    ctx.daemon_storage = storage;
    ctx.history_depth = 10.0;
    let answer = routes(ctx).get("/api/daemon").await;
    answer.json()["triggerHistory"].clone()
}

#[test]
fn history_without_a_storage_has_no_fires() {
    run(async {
        assert_eq!(
            history("t1", TriggerType::Cron, None).await,
            json!([{"triggerName": "t1", "type": "cron", "fires": []}])
        );
    });
}

#[test]
fn history_maps_the_stored_fires() {
    run(async {
        let store = store();
        // The newest first, as the storage hands them out.
        for (timestamp, result, duration_ms) in [
            (1_700_000_000_000.0, TriggerFireResult::Success, Some(120.0)),
            (1_699_999_999_000.0, TriggerFireResult::Failure, None),
        ] {
            store
                .storage
                .insert_trigger_fire_history(&TriggerFireInsert {
                    trigger_name: "t2".to_owned(),
                    result,
                    duration_ms,
                    task_id: None,
                    timestamp,
                })
                .unwrap();
        }
        let result = history("t2", TriggerType::Webhook, Some(store.storage.clone())).await;
        assert_eq!(result.as_array().unwrap().len(), 1);
        let fires = result[0]["fires"].as_array().unwrap();
        assert_eq!(fires.len(), 2);
        assert_eq!(fires[0]["result"], "success");
        assert_eq!(fires[0]["durationMs"], 120);
        assert_eq!(fires[1]["result"], "failure");
        assert_eq!(fires[1]["durationMs"], Value::Null);
    });
}

#[test]
fn history_of_a_failing_storage_has_no_fires() {
    run(async {
        let dir = TempDir::new("strada-daemon-routes");
        // A directory where the database file would be: every read of it throws.
        let storage = Rc::new(DaemonStorage::new(
            sb_sqlite::Db::spawn().unwrap(),
            dir.path(),
        ));
        assert!(storage.get_trigger_fire_history("t3", 10.0).is_err());
        let result = history("t3", TriggerType::Cron, Some(storage)).await;
        assert_eq!(result[0]["fires"], json!([]));
    });
}

// ─── who decided ─────────────────────────────────────────────────────────────

const OWNER: &str = "owner-profile";

/// The stored decision after `action` asked with these headers, on an instance with an owner.
async fn decided(action: &str, headers: &[(&str, &str)]) -> (u16, &'static str, Option<String>) {
    let queued = queued(30.0);
    let routes = queued.routes();
    pin_identities(&[OWNER, "guest-profile"]);
    let answer = routes.send("POST", &queued.url(action), headers, "").await;
    let (status, decided_by) = queued.stored();
    (answer.status, status, decided_by)
}

#[test]
fn a_verified_profile_is_recorded_as_the_decider() {
    run(async {
        let token = format!("token-{OWNER}");
        let headers = [
            ("x-strada-profile-id", OWNER),
            ("x-strada-profile-token", token.as_str()),
        ];
        assert_eq!(
            decided("approve", &headers).await,
            (200, "approved", Some(OWNER.to_owned()))
        );
    });
}

#[test]
fn a_caller_that_proved_no_identity_is_recorded_as_nobody() {
    run(async {
        assert_eq!(decided("deny", &[]).await, (200, "denied", None));
    });
}

#[test]
fn a_claimed_id_with_a_token_that_does_not_verify_names_nobody() {
    run(async {
        let headers = [
            ("x-strada-profile-id", OWNER),
            ("x-strada-profile-token", "guessed"),
        ];
        let (_, status, decided_by) = decided("approve", &headers).await;
        assert_eq!((status, decided_by), ("approved", None));
    });
}
