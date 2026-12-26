//! Random worlds of the original loop (`fixtures/sb-daemon/W9-DMN1/loop_paths.ts`), replayed step
//! by step: the paths the scripted sequences of `tick_replay.rs` do not reach.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use common::world::{Bus, Ledger, Tasks, Trace, flush, set_clock, text};
use sb_budget::budget::{
    budget_config_store::BudgetConfigStorage, budget_types::*, owner::OwnerRow,
    reservations::ReservationRow, unified_budget_manager::*,
};
use sb_budget::daemon::budget::budget_tracker::{BudgetTracker, CostOptions};
use sb_contracts::AppError;
use sb_contracts::config::subsystem_config_types::{
    DaemonBackoffConfig, DaemonBudgetConfig, DaemonConfig, DaemonHeartbeatConfig,
    DaemonSecurityConfig, DaemonTriggersConfig,
};
use sb_contracts::daemon::daemon_types::{
    BaseTriggerDef, ChecklistItem, ChecklistPriority, ChecklistTriggerDef, ITrigger,
    TriggerMetadata, TriggerState, TriggerType,
};
use sb_contracts::{LocalFuture, traits::AgentCoreLoop};
use sb_daemon::daemon::dedup::trigger_deduplicator::TriggerDeduplicator;
use sb_daemon::daemon::heartbeat_loop::{
    ConsolidationCycle, ConsolidationEngine, DeployReadiness, DeployTrigger,
};
use sb_daemon::daemon::heartbeat_loop::{
    HeartbeatLoop, HeartbeatParts, IdentityActivity, TriggerFireOutcome,
};
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::security::daemon_security_policy::DaemonSecurityPolicy;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::checklist_trigger::ChecklistTrigger;
use sb_daemon::daemon::triggers::cron_trigger::CronTrigger;
use sb_daemon::daemon::triggers::file_watch_trigger::*;
use sb_daemon::daemon::triggers::webhook_trigger::WebhookTrigger;
use sb_js::json::{Object, Value, parse};
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry, SuccessKind,
};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_replay::{Case, Outcome, TempDir, number, object, to_number};

/// A member of an object, `undefined` when it has none.
fn member<'a>(value: &'a Value, key: &str) -> &'a Value {
    static NONE: Value = Value::Undefined;
    match value {
        Value::Object(o) => o.get(key).unwrap_or(&NONE),
        _ => &NONE,
    }
}

fn string(value: &Value, key: &str) -> Option<String> {
    member(value, key).as_str().map(|s| s.to_string_lossy())
}

fn required(value: &Value, key: &str) -> String {
    string(value, key).unwrap_or_else(|| panic!("no {key}"))
}

fn num(value: &Value, key: &str) -> Option<f64> {
    match member(value, key) {
        Value::Undefined | Value::Null => None,
        v => Some(to_number(v)),
    }
}

fn flag(value: &Value, key: &str) -> bool {
    matches!(member(value, key), Value::Bool(true))
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    match member(value, key) {
        Value::Array(items) => items,
        _ => &[],
    }
}

/// The script's stand-in trigger, whose behaviour the steps change.
struct Fake {
    name: String,
    action: String,
    kind: TriggerType,
    cooldown: Option<f64>,
    flags: RefCell<Object>,
}

impl Fake {
    fn thrown(&self, flag: &str) -> Result<(), AppError> {
        match self.flags.borrow().get(flag).and_then(Value::as_str) {
            Some(message) if !message.to_string_lossy().is_empty() => {
                Err(AppError::new(message.to_string_lossy()))
            }
            _ => Ok(()),
        }
    }
}

impl ITrigger for Fake {
    fn metadata(&self) -> TriggerMetadata {
        TriggerMetadata {
            name: self.name.clone(),
            description: self.action.as_str().into(),
            r#type: self.kind,
            cooldown_seconds: self.cooldown,
        }
    }
    fn should_fire(&self, _now: f64) -> Result<bool, AppError> {
        self.thrown("throwShouldFire")?;
        Ok(!matches!(
            self.flags.borrow().get("due"),
            Some(Value::Bool(false))
        ))
    }
    fn on_fired(&self, _now: f64) -> Result<(), AppError> {
        self.thrown("throwOnFired")
    }
    fn on_submit_failed(&self, _now: f64) -> Result<(), AppError> {
        self.thrown("throwOnSubmitFailed")
    }
    fn dispose(&self) -> Option<LocalFuture<'_, Result<(), AppError>>> {
        self.flags.borrow().get("throwDispose")?;
        Some(Box::pin(std::future::ready(self.thrown("throwDispose"))))
    }
    fn get_next_run(&self) -> Result<Option<f64>, AppError> {
        Ok(None)
    }
    fn get_state(&self) -> TriggerState {
        if matches!(self.flags.borrow().get("disabled"), Some(Value::Bool(true))) {
            TriggerState::Disabled
        } else if matches!(self.flags.borrow().get("paused"), Some(Value::Bool(true))) {
            TriggerState::Paused
        } else {
            TriggerState::Active
        }
    }
}

#[derive(Default)]
struct Wallet {
    entries: RefCell<Vec<BudgetEntry>>,
    config: RefCell<Object>,
    held: RefCell<Vec<ReservationRow>>,
}
impl Wallet {
    fn sum(&self, since: f64, f: impl Fn(&BudgetEntry) -> bool) -> f64 {
        self.entries
            .borrow()
            .iter()
            .filter(|e| e.timestamp >= since && f(e))
            .fold(0.0, |a, e| a + e.cost_usd)
    }
}
impl BudgetConfigStorage for Wallet {
    fn set_budget_config(&self, k: &str, v: &str) -> Result<(), AppError> {
        self.config.borrow_mut().insert(k, v);
        Ok(())
    }
    fn get_all_budget_config(&self) -> Result<Object, AppError> {
        Ok(self.config.borrow().clone())
    }
}
impl BudgetStorage for Wallet {
    fn capabilities(&self) -> StorageCapabilities {
        StorageCapabilities {
            insert_with_source: true,
            list: true,
            ..StorageCapabilities::default()
        }
    }
    fn budget_transaction(
        &self,
        w: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        w()
    }
    fn insert_budget_entry(&self, e: BudgetEntry) -> Result<(), AppError> {
        self.entries.borrow_mut().push(e);
        Ok(())
    }
    fn insert_budget_entry_with_source(&self, e: BudgetEntry) -> Result<(), AppError> {
        self.entries.borrow_mut().push(e);
        Ok(())
    }
    fn sum_budget_since(&self, s: f64) -> Result<f64, AppError> {
        Ok(self.sum(s, |_| true))
    }
    fn sum_budget_by_source(&self, s: f64) -> Result<Object, AppError> {
        let mut o = Object::new();
        for e in self.entries.borrow().iter().filter(|e| e.timestamp >= s) {
            let b = match o.get(e.source.as_str()) {
                Some(Value::Number(n)) => *n,
                _ => 0.0,
            };
            o.insert(e.source.as_str(), Value::Number(b + e.cost_usd));
        }
        Ok(o)
    }
    fn sum_budget_for_source(&self, src: &str, s: f64) -> Result<f64, AppError> {
        Ok(self.sum(s, |e| e.source == src))
    }
    fn sum_budget_since_for_agent(&self, _: f64, _: &str) -> Result<f64, AppError> {
        Ok(0.0)
    }
    fn get_daily_history(&self, _: f64) -> Result<Vec<DailyHistoryRow>, AppError> {
        Ok(vec![])
    }
    fn upsert_budget_reservation(&self, _: ReservationRow) -> Result<(), AppError> {
        unreachable!()
    }
    fn charge_budget_reservation(&self, _: &str, _: f64, _: f64) -> Result<(), AppError> {
        unreachable!()
    }
    fn delete_budget_reservation(&self, _: &str) -> Result<(), AppError> {
        unreachable!()
    }
    fn reconcile_budget_reservation(&self, _: &str, _: f64) -> Result<bool, AppError> {
        unreachable!()
    }
    fn list_budget_reservations(&self) -> Result<Vec<ReservationRow>, AppError> {
        Ok(self.held.borrow().clone())
    }
    fn touch_budget_owner(&self, _: f64, _: &str, _: f64, _: &str) -> Result<(), AppError> {
        unreachable!()
    }
    fn list_budget_owners(&self) -> Result<Vec<OwnerRow>, AppError> {
        unreachable!()
    }
    fn prune_budget_owners(&self, _: f64) -> Result<(), AppError> {
        unreachable!()
    }
}
struct WalletBus(Rc<Trace>);
impl BudgetEventBus for WalletBus {
    fn emit(&self, e: BudgetEvent) -> Result<(), AppError> {
        let n = match e {
            BudgetEvent::Exceeded(_) => "budget:exceeded",
            BudgetEvent::Warning(_) => "budget:warning",
            _ => "budget:config_updated",
        };
        self.0.events.borrow_mut().push(object([("name", text(n))]));
        Ok(())
    }
}
fn say(t: &str) {
    let _ = sb_log::get_logger_safe().debug(format!("<{t}>"), None);
}
#[derive(Default)]
struct Modes {
    mode: RefCell<std::collections::HashMap<String, String>>,
    gate: RefCell<std::collections::HashMap<String, Rc<RefCell<Option<String>>>>>,
}
impl Modes {
    fn get(&self, who: &str, default: &str) -> String {
        self.mode
            .borrow()
            .get(who)
            .cloned()
            .unwrap_or(default.to_owned())
    }
}
/// A promise settled from outside.
struct Hang(Rc<RefCell<Option<String>>>);
impl std::future::Future for Hang {
    type Output = String;
    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<String> {
        match self.0.borrow().clone() {
            Some(v) => std::task::Poll::Ready(v),
            None => {
                let w = cx.waker().clone();
                WAKERS.with(|x| x.borrow_mut().push(w));
                std::task::Poll::Pending
            }
        }
    }
}
thread_local! { static WAKERS: RefCell<Vec<std::task::Waker>> = const { RefCell::new(Vec::new()) }; }
impl Modes {
    fn hang(&self, who: &str) -> Hang {
        let cell = Rc::new(RefCell::new(None));
        self.gate.borrow_mut().insert(who.to_owned(), cell.clone());
        Hang(cell)
    }
    fn release(&self, who: &str, v: &str) {
        if let Some(g) = self.gate.borrow_mut().remove(who) {
            *g.borrow_mut() = Some(v.to_owned());
            let all = WAKERS.with(|x| std::mem::take(&mut *x.borrow_mut()));
            for w in all {
                w.wake();
            }
        }
    }
}
struct Engine(Rc<Modes>);
impl ConsolidationEngine for Engine {
    fn run_cycle(
        &self,
        signal: sb_rt::AbortSignal,
    ) -> LocalFuture<'static, Result<ConsolidationCycle, AppError>> {
        let m = self.0.clone();
        Box::pin(async move {
            say("engine");
            let mut mode = m.get("engine", "completed");
            if mode == "hang" {
                let h = m.hang("engine");
                mode = h.await;
                say(&format!("engine aborted {}", signal.aborted()));
            }
            if mode == "throw" {
                return Err(AppError::new("engine broke"));
            }
            Ok(ConsolidationCycle {
                status: mode,
                processed: 3.0,
                remaining: 1.0,
                clusters_found: 2.0,
                cost_usd: 0.25,
            })
        })
    }
}
struct Core(Rc<Modes>);
impl AgentCoreLoop for Core {
    fn tick(&self) -> LocalFuture<'static, Result<(), AppError>> {
        let m = self.0.clone();
        Box::pin(async move {
            say("core");
            let mut mode = m.get("core", "ok");
            if mode == "hang" {
                let h = m.hang("core");
                mode = h.await;
            }
            if mode == "throw" {
                Err(AppError::new("core broke"))
            } else {
                Ok(())
            }
        })
    }
    fn on_user_activity(&self, c: Option<&str>) {
        say(&format!("core user {}", c.unwrap_or("undefined")));
    }
}
struct Deploys(Rc<Modes>);
impl DeployTrigger for Deploys {
    fn trigger_readiness_check(&self) -> LocalFuture<'static, Result<DeployReadiness, AppError>> {
        let m = self.0.clone();
        Box::pin(async move {
            say("deploy");
            let mut mode = m.get("deploy", "ready");
            if mode == "hang" {
                let h = m.hang("deploy");
                mode = h.await;
            }
            if mode == "throw" {
                Err(AppError::new("deploy broke"))
            } else {
                Ok(DeployReadiness {
                    ready: mode == "ready",
                })
            }
        })
    }
}
struct Watched(String);
impl FileWatch for Watched {
    fn close(&self) -> sb_rt::Task<()> {
        say(&format!("closed {}", self.0));
        sb_rt::start(async {})
    }
}
struct Backend {
    name: String,
    sink: RefCell<Option<EventSink>>,
}
impl FileWatchBackend for Backend {
    fn watch(&self, _: &str, _: WatchOptions, sink: EventSink) -> Rc<dyn FileWatch> {
        *self.sink.borrow_mut() = Some(sink);
        Rc::new(Watched(self.name.clone()))
    }
}

struct Activity;

impl IdentityActivity for Activity {
    fn record_activity(&self) -> Result<(), AppError> {
        // In the log, between the lines around it.
        let _ = sb_log::get_logger_safe().debug("<activity>", None);
        Ok(())
    }
}

fn config(world: &Value) -> DaemonConfig {
    let n = |key: &str| num(world, key).unwrap_or_else(|| panic!("no {key}"));
    DaemonConfig {
        heartbeat: DaemonHeartbeatConfig {
            interval_ms: n("intervalMs"),
            heartbeat_file: "HEARTBEAT.md".to_owned(),
            idle_pause: flag(world, "idlePause"),
        },
        security: DaemonSecurityConfig {
            approval_timeout_min: n("approvalTimeoutMin"),
            auto_approve_tools: Vec::new(),
        },
        budget: DaemonBudgetConfig {
            daily_budget_usd: num(world, "dailyBudgetUsd"),
            warn_pct: n("warnPct"),
            limit_scope: None,
        },
        backoff: DaemonBackoffConfig {
            base_cooldown_ms: n("baseCooldownMs"),
            max_cooldown_ms: n("maxCooldownMs"),
            failure_threshold: n("failureThreshold"),
        },
        timezone: required(world, "timezone"),
        triggers: DaemonTriggersConfig {
            webhook_secret: None,
            webhook_rate_limit: "10/min".to_owned(),
            dedup_window_ms: n("dedupWindowMs"),
            default_debounce_ms: 500.0,
            checklist_morning_hour: 9.0,
            checklist_afternoon_hour: 14.0,
            checklist_evening_hour: 18.0,
        },
        trigger_fire_retention_days: n("retentionDays"),
    }
}

fn outcome(outcome: &TriggerFireOutcome) -> Value {
    match outcome {
        TriggerFireOutcome::Submitted { task_id } => {
            object([("status", text("submitted")), ("taskId", text(task_id))])
        }
        TriggerFireOutcome::Approval => object([("status", text("approval"))]),
        TriggerFireOutcome::Refused { gate, reason } => object([
            ("status", text("refused")),
            ("gate", text(gate.as_str())),
            ("reason", text(reason)),
        ]),
        TriggerFireOutcome::NotFound => object([("status", text("not_found"))]),
    }
}

/// The lines the loop logged since `from`, as the script's logger keeps them.
fn logged(file: &str, from: &mut usize) -> Value {
    let all = std::fs::read_to_string(file).unwrap_or_default();
    let new = all.split_at(*from).1.to_owned();
    // A byte offset into the file.
    #[allow(clippy::disallowed_methods)]
    {
        *from += new.len();
    }
    let lines = new.lines().map(|line| {
        let mut entry = match parse(line).unwrap() {
            Value::Object(ref o) => o.clone(),
            _ => panic!("not a log line: {line}"),
        };
        entry.remove("timestamp");
        entry.remove("service");
        if entry.get("message").and_then(Value::as_str) == Some(&"<activity>".into()) {
            return object([("level", text("activity"))]);
        }
        Value::Object(entry)
    });
    Value::Array(lines.collect())
}

fn mask(value: &Value) -> Value {
    let uuid =
        |s: &str| s.chars().count() == 36 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    match value {
        Value::String(s) if uuid(&s.to_string_lossy()) => text("<id>"),
        Value::Array(items) => Value::Array(items.iter().map(mask).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), mask(v))).collect()),
        other => other.clone(),
    }
}

fn rows(file: &str) -> Value {
    let connection = sb_sqlite::open_database(file).unwrap();
    let all = |sql: &str| {
        Value::Array(
            sb_sqlite::all(&connection, sql, &[])
                .unwrap()
                .into_iter()
                .map(Value::Object)
                .collect(),
        )
    };
    object([
        (
            "circuit",
            all("SELECT * FROM circuit_breaker_state ORDER BY trigger_name"),
        ),
        ("state", all("SELECT * FROM daemon_state ORDER BY key")),
        (
            "fires",
            sb_sqlite::all(
                &connection,
                "SELECT * FROM trigger_fire_history ORDER BY id",
                &[],
            )
            .map(|r| Value::Array(r.into_iter().map(Value::Object).collect()))
            .unwrap_or(Value::Array(vec![])),
        ),
        (
            "approvals",
            all(
                "SELECT tool_name, params, trigger_name, status, created_at, decided_at, decided_by, expires_at FROM approval_queue ORDER BY created_at, tool_name",
            ),
        ),
        (
            "audit",
            all(
                "SELECT tool_name, params_summary, decision, decided_by, trigger_name, timestamp FROM audit_log ORDER BY id",
            ),
        ),
    ])
}

async fn run(world: Value, log: Rc<(String, Cell<usize>)>) -> Value {
    set_clock(num(&world, "start").unwrap());
    sb_records::host::test_hooks::set_now(None);
    let dir = TempDir::new().unwrap();
    let file = dir.join("daemon.db");
    let storage = Rc::new(DaemonStorage::new(
        sb_sqlite::Db::spawn().unwrap(),
        file.clone(),
    ));
    storage.initialize().unwrap();

    let trace = Rc::new(Trace::default());
    let wallet = Rc::new(Wallet::default());
    if let Value::Object(o) = member(&world, "unified") {
        *wallet.config.borrow_mut() = o.clone();
    }
    let mut steps = Vec::new();
    let mut seen = log.1.get();
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Env::default());
    let mut kept: Vec<HeartbeatLoop> = Vec::new();
    for life in list(&world, "lives") {
        let tasks = Rc::new(Tasks::new(Rc::clone(&trace)));
        let config = config(&world);
        let timezone = config.timezone.clone();

        let registry = Rc::new(TriggerRegistry::new());
        let mut fakes: Vec<Rc<Fake>> = Vec::new();
        let mut files: Vec<(String, EventSink)> = Vec::new();
        let mut webhooks: Vec<(String, Rc<WebhookTrigger>)> = Vec::new();
        for def in list(life, "triggers") {
            let name = required(def, "name");
            let action = required(def, "action");
            let cooldown = num(def, "cooldown");
            let base = BaseTriggerDef {
                name: name.clone(),
                action: action.as_str().into(),
                timeout: None,
                enabled: None,
                cooldown,
            };
            let trigger: Rc<dyn ITrigger> = match required(def, "type").as_str() {
                "cron" => Rc::new(
                    CronTrigger::new(
                        TriggerMetadata {
                            name: name.clone(),
                            description: action.as_str().into(),
                            r#type: TriggerType::Cron,
                            cooldown_seconds: cooldown,
                        },
                        &required(def, "cron"),
                        Some(&timezone),
                    )
                    .unwrap(),
                ),
                "checklist" => {
                    let items = list(def, "items")
                        .iter()
                        .map(|item| ChecklistItem {
                            text: required(item, "text").as_str().into(),
                            checked: flag(item, "checked"),
                            priority: match required(item, "priority").as_str() {
                                "high" => ChecklistPriority::High,
                                "low" => ChecklistPriority::Low,
                                _ => ChecklistPriority::Medium,
                            },
                            schedule: string(item, "schedule"),
                            multiline_description: string(item, "multilineDescription")
                                .map(|s| s.as_str().into()),
                        })
                        .collect();
                    let def = ChecklistTriggerDef { base, items };
                    Rc::new(ChecklistTrigger::new(&def, Some(&timezone)).unwrap())
                }
                "webhook" => {
                    let hook = Rc::new(WebhookTrigger::new(
                        &name,
                        &action.as_str().into(),
                        cooldown,
                    ));
                    webhooks.push((name.clone(), Rc::clone(&hook)));
                    hook
                }
                "watch" => {
                    let backend = Backend {
                        name: name.clone(),
                        sink: RefCell::default(),
                    };
                    let d = sb_contracts::daemon::daemon_types::FileWatchTriggerDef {
                        base,
                        path: "/nowhere-at-all".into(),
                        pattern: string(def, "pattern"),
                        debounce: num(def, "debounce"),
                        recursive: match member(def, "recursive") {
                            Value::Bool(b) => Some(*b),
                            _ => None,
                        },
                        ignore: match member(def, "ignore") {
                            Value::Array(a) => Some(
                                a.iter()
                                    .map(|v| v.as_str().unwrap().to_string_lossy())
                                    .collect(),
                            ),
                            _ => None,
                        },
                    };
                    let t = FileWatchTrigger::new(&d, &backend).unwrap();
                    files.push((name.clone(), backend.sink.borrow().clone().unwrap()));
                    Rc::new(t)
                }
                _ => {
                    let flags = match member(def, "flags") {
                        Value::Object(o) => o.clone(),
                        _ => Object::new(),
                    };
                    let kind = match required(def, "kind").as_str() {
                        "cron" => TriggerType::Cron,
                        "file-watch" => TriggerType::FileWatch,
                        "webhook" => TriggerType::Webhook,
                        "checklist" => TriggerType::Checklist,
                        _ => TriggerType::Deploy,
                    };
                    let fake = Rc::new(Fake {
                        name: name.clone(),
                        action: action.clone(),
                        kind,
                        cooldown,
                        flags: RefCell::new(flags),
                    });
                    fakes.push(Rc::clone(&fake));
                    fake
                }
            };
            registry.register(trigger).unwrap();
        }

        let budget = Rc::new(BudgetTracker::new(
            Rc::new(Ledger(Rc::clone(&storage))),
            config.budget.clone(),
        ));
        let bus = Rc::new(Bus(Rc::clone(&trace)));
        let queue = Rc::new(ApprovalQueue::new(
            Rc::clone(&storage),
            config.security.approval_timeout_min,
            Some(bus.clone()),
        ));
        let policy = Rc::new(DaemonSecurityPolicy::new(
            Box::new(|_| Some(false)),
            Rc::clone(&queue),
            HashSet::new(),
            false,
        ));
        let dedup_window = config.triggers.dedup_window_ms;
        let registry2 = registry.clone();
        let heartbeat = HeartbeatLoop::new(HeartbeatParts {
            registry,
            task_manager: tasks.clone(),
            budget_tracker: Rc::clone(&budget),
            security_policy: Rc::clone(&policy),
            approval_queue: Rc::clone(&queue),
            storage: Rc::clone(&storage),
            identity_manager: Some(Rc::new(Activity)),
            event_bus: bus,
            config,
            deduplicator: Some(Rc::new(TriggerDeduplicator::new(dedup_window))),
            provider_health: health.clone(),
        });

        if let Some(mode) = string(&world, "recorder") {
            queue.set_project_history_recorder(Some(Rc::new(move |i| {
                let mut o = Object::new();
                o.insert("kind", text(&i.kind));
                o.insert("summary", Value::String(i.summary.clone()));
                if let Some(w) = &i.owner {
                    let mut u = Object::new();
                    if let Some(x) = &w.user_id {
                        u.insert("userId", Value::String(x.clone()));
                    }
                    o.insert("owner", Value::Object(u));
                }
                if let Some(p) = &i.payload {
                    let mut p = p.clone();
                    p.insert("approvalId", text("<id>"));
                    o.insert("payload", Value::Object(p));
                }
                say(&format!(
                    "recorded {}",
                    sb_js::json::stringify(&Value::Object(o)).unwrap()
                ));
                if mode == "throw" {
                    Err(AppError::new("no history"))
                } else {
                    Ok(None)
                }
            })));
        }
        let manager = matches!(member(&world, "unified"), Value::Object(_)).then(|| {
            Rc::new(UnifiedBudgetManager::new(
                wallet.clone(),
                Rc::new(WalletBus(trace.clone())),
                Some(Rc::new(|_| None)),
                BudgetProcessOptions::default(),
            ))
        });
        if let Some(m) = &manager {
            heartbeat.set_unified_budget_manager(m.clone());
        }
        let modes = Rc::new(Modes::default());
        if let Some(m) = num(&world, "idleMinutes") {
            heartbeat.set_consolidation_engine(Rc::new(Engine(modes.clone())), m);
        }
        if flag(&world, "core") {
            heartbeat.set_agent_core(Rc::new(Core(modes.clone())));
        }
        if flag(&world, "deploy") {
            heartbeat.set_deploy_trigger(Rc::new(Deploys(modes.clone())));
        }
        logged(&log.0, &mut seen);
        for step in list(life, "steps") {
            trace.events.borrow_mut().clear();
            trace.submits.borrow_mut().clear();
            let mut result = None;
            let mut thrown: Option<String> = None;
            macro_rules! t {
                ($e:expr) => {
                    match $e {
                        Ok(v) => Some(v),
                        Err(e) => {
                            thrown = Some(
                                AppError::from(sb_daemon::daemon::error::DaemonError::from(e))
                                    .message,
                            );
                            None
                        }
                    }
                };
            }
            match required(step, "op").as_str() {
                "wait" => {
                    sb_rt::sleep(num(step, "ms").unwrap()).await;
                }
                "file" => {
                    let n = required(step, "name");
                    let s = files.iter().find(|f| f.0 == n).unwrap().1.clone();
                    let p = required(step, "path");
                    s(match required(step, "kind").as_str() {
                        "add" => WatchEvent::Add(p),
                        "change" => WatchEvent::Change(p),
                        _ => WatchEvent::Unlink(p),
                    });
                }
                "fileError" => {
                    let n = required(step, "name");
                    let s = files.iter().find(|f| f.0 == n).unwrap().1.clone();
                    s(WatchEvent::Error(required(step, "message")));
                }
                "states" => {
                    result = Some(Value::Array(
                        registry2
                            .get_all()
                            .iter()
                            .map(|t| {
                                let m = t.metadata();
                                Value::Array(vec![
                                    text(&m.name),
                                    text(t.get_state().as_str()),
                                    Value::String(m.description.clone()),
                                    m.cooldown_seconds.map_or(Value::Null, number),
                                    t.get_next_run().unwrap().map_or(Value::Null, number),
                                    heartbeat
                                        .get_circuit_breaker(&m.name)
                                        .map_or(Value::Null, |c| text(c.get_state().as_str())),
                                ])
                            })
                            .collect(),
                    ));
                }
                "reset" => {
                    if let Some(c) = heartbeat.get_circuit_breaker(&required(step, "name")) {
                        c.reset();
                    }
                }
                "mode" => {
                    modes
                        .mode
                        .borrow_mut()
                        .insert(required(step, "who"), required(step, "value"));
                }
                "release" => modes.release(&required(step, "who"), &required(step, "value")),
                "user" => heartbeat.on_user_activity(string(step, "chat").as_deref()),
                "userTask" => tasks.add(&required(step, "task"), string(step, "origin").as_deref()),
                "settled" => {
                    t!(heartbeat.on_task_settled(&required(step, "task")));
                }
                "hold" => {
                    let mut h = wallet.held.borrow_mut();
                    let id = format!("h{}", h.len());
                    h.push(ReservationRow {
                        id,
                        source: required(step, "source"),
                        source_id: None,
                        estimate_usd: num(step, "usd").unwrap(),
                        charged_usd: 0.0,
                        owner_pid: 1.0,
                        owner_generation: None,
                        owner_host: None,
                        created_at: sb_rt::date_now(),
                        claim_seq: None,
                        last_activity_at: None,
                        reconciled_at: None,
                    });
                }
                "unhold" => wallet.held.borrow_mut().clear(),
                "wallet" => {
                    if let Some(m) = &manager {
                        m.record_cost(
                            num(step, "usd").unwrap(),
                            if required(step, "source") == "daemon" {
                                BudgetSource::Daemon
                            } else {
                                BudgetSource::Chat
                            },
                            &CostMetadata::default(),
                        )
                        .unwrap();
                    }
                }
                "sql" => {
                    let c = sb_sqlite::open_database(&file).unwrap();
                    if let Err(e) = sb_sqlite::exec(&c, &required(step, "sql")) {
                        thrown = Some(e.to_string());
                    }
                }
                "decide" => {
                    if let Some(p) = t!(queue.get_pending()) {
                        let id = p
                            .get(num(step, "index").unwrap() as usize)
                            .map_or("nobody".to_owned(), |e| e.id.clone());
                        let by = string(step, "by");
                        let r = if flag(step, "deny") {
                            queue.deny(&id, by.as_deref())
                        } else {
                            queue.approve(&id, by.as_deref())
                        };
                        result = t!(r).map(|d| {
                            object([
                                ("applied", d.applied.into()),
                                ("status", text(d.status_text())),
                            ])
                        });
                    }
                }
                "expire" => {
                    t!(queue.expire_stale());
                }
                "enqueueUrgent" => {
                    use sb_contracts::config::subsystem_config_types::UrgencyLevel as U;
                    let Value::Object(params) = member(step, "params") else {
                        panic!()
                    };
                    let u = string(step, "urgency").map(|u| match u.as_str() {
                        "low" => U::Low,
                        "high" => U::High,
                        "critical" => U::Critical,
                        _ => panic!(),
                    });
                    t!(queue.enqueue(
                        &required(step, "tool"),
                        params,
                        string(step, "trigger").as_deref(),
                        u
                    ));
                }
                "pending" => {
                    if let Some(p) = t!(queue.get_pending())
                        && let Some(a) = t!(queue.get_audit_log(num(step, "limit")))
                    {
                        let o = |o: &mut Object, k: &str, v: Option<Value>| {
                            if let Some(v) = v {
                                o.insert(k, v);
                            }
                        };
                        let p = p
                            .iter()
                            .map(|e| {
                                let mut x = Object::new();
                                x.insert("id", text(&e.id));
                                x.insert("toolName", text(&e.tool_name));
                                x.insert("params", Value::Object(e.params.clone()));
                                o(&mut x, "triggerName", e.trigger_name.as_deref().map(text));
                                x.insert("status", text(e.status.as_str()));
                                x.insert("createdAt", number(e.created_at));
                                x.insert("expiresAt", number(e.expires_at));
                                Value::Object(x)
                            })
                            .collect();
                        let a = a
                            .iter()
                            .map(|e| {
                                let mut x = Object::new();
                                x.insert("id", number(e.id));
                                x.insert("toolName", text(&e.tool_name));
                                o(
                                    &mut x,
                                    "paramsSummary",
                                    e.params_summary.clone().map(Value::String),
                                );
                                x.insert("decision", text(&e.decision));
                                o(&mut x, "decidedBy", e.decided_by.as_deref().map(text));
                                o(&mut x, "triggerName", e.trigger_name.as_deref().map(text));
                                x.insert("timestamp", number(e.timestamp));
                                Value::Object(x)
                            })
                            .collect();
                        result = Some(Value::Array(vec![Value::Array(p), Value::Array(a)]));
                    }
                }
                "start" => {
                    t!(heartbeat.start());
                }
                "stop" => {
                    t!(heartbeat.stop());
                }
                "shutdown" => {
                    t!(heartbeat.clone().shutdown().await);
                }
                "at" => {
                    let d = num(step, "t").unwrap() - sb_rt::date_now();
                    if d > 0.0 {
                        sb_rt::sleep(d).await;
                    }
                }
                "tick" => {
                    let h = heartbeat.clone();
                    let run = sb_rt::start(async move { h.tick().await.map_err(AppError::from) });
                    sb_rt::detach("t", async move {
                        if let Err(e) = run.await {
                            say(&format!("tick failed {}", e.message));
                        }
                        Ok(())
                    });
                }
                "fire" => {
                    result =
                        t!(heartbeat.fire_now(&required(step, "name"), None)).map(|o| outcome(&o));
                }
                "settle" => {
                    let mut id = required(step, "task");
                    if id == "last" {
                        id = tasks.last();
                    }
                    thrown = tasks.settle2(&id, &required(step, "event"));
                }
                "push" => {
                    let name = required(step, "name");
                    let hook = &webhooks.iter().find(|(n, _)| *n == name).unwrap().1;
                    hook.push_event(
                        required(step, "action").as_str().into(),
                        string(step, "source").map(|s| s.as_str().into()),
                        None,
                    );
                }
                "flag" => {
                    let name = required(step, "name");
                    let fake = fakes.iter().find(|f| f.name == name).unwrap();
                    fake.flags
                        .borrow_mut()
                        .insert(required(step, "flag"), member(step, "value").clone());
                }
                "foreground" => tasks.foreground.set(flag(step, "value")),
                "submitMode" => *tasks.submit_mode.borrow_mut() = required(step, "value"),
                "spend" => budget
                    .record_cost(
                        num(step, "usd").unwrap(),
                        Some(CostOptions {
                            trigger_name: string(step, "name"),
                            ..CostOptions::default()
                        }),
                    )
                    .unwrap(),
                "providers" => {
                    for _ in 0..10 {
                        if flag(step, "down") {
                            health.record_failure("alpha", "quota");
                        } else {
                            health.record_success("alpha", SuccessKind::Real);
                        }
                    }
                }
                "approve" => {
                    let pending = queue.get_pending().unwrap();
                    let index = num(step, "index").unwrap() as usize;
                    if let Some(entry) = pending.get(index) {
                        let decided = if flag(step, "deny") {
                            queue.deny(&entry.id, Some("operator"))
                        } else {
                            queue.approve(&entry.id, Some("operator"))
                        }
                        .unwrap();
                        result = Some(object([
                            ("applied", decided.applied.into()),
                            ("status", text(decided.status_text())),
                        ]));
                    }
                }
                "enqueue" => {
                    let Value::Object(params) = member(step, "params") else {
                        panic!("params");
                    };
                    policy
                        .request_approval(
                            &required(step, "tool"),
                            params,
                            string(step, "trigger").as_deref(),
                        )
                        .unwrap();
                }
                "status" => {
                    let status = heartbeat.get_daemon_status().unwrap();
                    let mut usage = Object::new();
                    usage.insert("usedUsd", number(status.budget_usage.used_usd));
                    if let Some(limit) = status.budget_usage.limit_usd {
                        usage.insert("limitUsd", number(limit));
                    }
                    usage.insert("pct", number(status.budget_usage.pct));
                    usage.insert("scope", text(status.budget_usage.scope.as_str()));
                    result = Some(object([
                        ("running", status.running.into()),
                        ("intervalMs", number(status.interval_ms)),
                        ("triggerCount", number(status.trigger_count)),
                        ("lastTick", status.last_tick.map_or(Value::Null, number)),
                        ("budgetUsage", Value::Object(usage)),
                    ]));
                }
                other => panic!("unknown step {other}"),
            }
            flush().await;
            flush().await;
            flush().await;
            let mut seen_by_step = Object::new();
            seen_by_step.insert("events", Value::Array(trace.events.borrow().clone()));
            seen_by_step.insert("logs", logged(&log.0, &mut seen));
            seen_by_step.insert("submits", Value::Array(trace.submits.borrow().clone()));
            if let Some(result) = result {
                seen_by_step.insert("outcome", result);
            }
            if let Some(t) = thrown {
                seen_by_step.insert("thrown", text(t));
            }
            steps.push(mask(&Value::Object(seen_by_step)));
        }
        let _ = heartbeat.stop();
        if string(life, "end").as_deref() == Some("shutdown") {
            let _ = heartbeat.clone().shutdown().await;
        }
        kept.push(heartbeat);
    }
    storage.close().unwrap();
    log.1.set(seen);
    object([("steps", Value::Array(steps)), ("rows", mask(&rows(&file)))])
}

#[test]
fn random_worlds_of_the_loop_do_what_the_original_does() {
    let dir = TempDir::new().unwrap();
    let file = dir.join("daemon.log");
    sb_log::logger::create_logger_with_console("debug", &file, Box::new(std::io::sink())).unwrap();
    let log = Rc::new((file, Cell::new(0)));
    let mut run = |case: &Case| {
        std::fs::write(&log.0, "").unwrap();
        log.1.set(0);
        let world = case.input.clone();
        let log = Rc::clone(&log);
        Outcome::ok(
            sb_rt::run(async move {
                sb_rt::use_virtual_time();
                run(world, log).await
            })
            .unwrap(),
        )
    };
    sb_replay::assert_replay(&common::fixture("loop_paths.json"), &mut run);
}
