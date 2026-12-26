//! Scripted tick sequences of the original loop, replayed step by step.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use common::world::{Bus, Ledger, Tasks, Trace, flush, set_clock, text};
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
use sb_daemon::daemon::dedup::trigger_deduplicator::TriggerDeduplicator;
use sb_daemon::daemon::heartbeat_loop::{
    HeartbeatLoop, HeartbeatParts, IdentityActivity, TriggerFireOutcome,
};
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::security::daemon_security_policy::DaemonSecurityPolicy;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::checklist_trigger::ChecklistTrigger;
use sb_daemon::daemon::triggers::cron_trigger::CronTrigger;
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
    fn get_next_run(&self) -> Result<Option<f64>, AppError> {
        Ok(None)
    }
    fn get_state(&self) -> TriggerState {
        if matches!(self.flags.borrow().get("disabled"), Some(Value::Bool(true))) {
            TriggerState::Disabled
        } else {
            TriggerState::Active
        }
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
            interval_ms: 2_000_000_000.0,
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
            all("SELECT * FROM trigger_fire_history ORDER BY id"),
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
    let dir = TempDir::new().unwrap();
    let file = dir.join("daemon.db");
    let storage = Rc::new(DaemonStorage::new(
        sb_sqlite::Db::spawn().unwrap(),
        file.clone(),
    ));
    storage.initialize().unwrap();

    let trace = Rc::new(Trace::default());
    let tasks = Rc::new(Tasks::new(Rc::clone(&trace)));
    let config = config(&world);
    let timezone = config.timezone.clone();

    let registry = Rc::new(TriggerRegistry::new());
    let mut fakes: Vec<Rc<Fake>> = Vec::new();
    let mut webhooks: Vec<(String, Rc<WebhookTrigger>)> = Vec::new();
    for def in list(&world, "triggers") {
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
                        multiline_description: None,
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
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Env::default());
    let dedup_window = config.triggers.dedup_window_ms;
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

    let mut steps = Vec::new();
    let mut seen = log.1.get();
    logged(&log.0, &mut seen);
    for step in list(&world, "steps") {
        trace.events.borrow_mut().clear();
        trace.submits.borrow_mut().clear();
        let mut result = None;
        match required(step, "op").as_str() {
            "start" => heartbeat.start().unwrap(),
            "stop" => heartbeat.stop().unwrap(),
            "shutdown" => heartbeat.clone().shutdown().await.unwrap(),
            "at" => set_clock(num(step, "t").unwrap()),
            "tick" => heartbeat.clone().tick().await.unwrap(),
            "fire" => {
                result = Some(outcome(
                    &heartbeat.fire_now(&required(step, "name"), None).unwrap(),
                ));
            }
            "settle" => tasks.settle(&required(step, "task"), &required(step, "event")),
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
        let mut seen_by_step = Object::new();
        seen_by_step.insert("events", Value::Array(trace.events.borrow().clone()));
        seen_by_step.insert("logs", logged(&log.0, &mut seen));
        seen_by_step.insert("submits", Value::Array(trace.submits.borrow().clone()));
        if let Some(result) = result {
            seen_by_step.insert("outcome", result);
        }
        steps.push(mask(&Value::Object(seen_by_step)));
    }
    heartbeat.stop().unwrap();
    storage.close().unwrap();
    log.1.set(seen);
    object([("steps", Value::Array(steps)), ("rows", mask(&rows(&file)))])
}

#[test]
fn scripted_ticks_do_what_the_original_does() {
    let dir = TempDir::new().unwrap();
    let file = dir.join("daemon.log");
    sb_log::logger::create_logger_with_console("debug", &file, Box::new(std::io::sink())).unwrap();
    let log = Rc::new((file, Cell::new(0)));
    sb_replay::assert_replay(&common::fixture("tick.json"), |case: &Case| {
        let world = case.input.clone();
        let log = Rc::clone(&log);
        Outcome::ok(
            sb_rt::run(async move {
                sb_rt::use_virtual_time();
                run(world, log).await
            })
            .unwrap(),
        )
    });
}
