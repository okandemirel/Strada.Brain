//! The stand-ins of `heartbeat-loop.test.ts`. The loop takes the real storage, approval queue,
//! security policy and budget tracker, so what the original asked a spy, a case here reads from
//! `daemon.db`, the budget's storage, the events or the log.

// Each test file uses what it needs.
#![allow(dead_code, clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::io::Write;
use std::rc::Rc;
use std::sync::OnceLock;

use sb_budget::budget::budget_config_store::{
    BudgetConfigStorage, BudgetConfigUpdate, SubLimitsUpdate,
};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_budget::budget::events::{BudgetEvent, BudgetEventBus};
use sb_budget::budget::ledger::{BudgetEntry, BudgetStorage, DailyHistoryRow, StorageCapabilities};
use sb_budget::budget::owner::{BudgetProcessOptions, OwnerRow};
use sb_budget::budget::reservations::ReservationRow;
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_budget::daemon::budget::budget_tracker::{BudgetTracker, TrackerEntry, TrackerStorage};
use sb_contracts::config::subsystem_config_types::{
    DaemonBackoffConfig, DaemonBudgetConfig, DaemonConfig, DaemonHeartbeatConfig,
    DaemonSecurityConfig, DaemonTriggersConfig,
};
use sb_contracts::daemon::daemon_events::{DaemonEvent, TriggerFiredEvent};
use sb_contracts::daemon::daemon_types::{ITrigger, TriggerMetadata, TriggerState, TriggerType};
use sb_contracts::tasks::types::TaskStatus;
use sb_contracts::traits::TaskControl;
use sb_contracts::{AppError, LocalFuture};
use sb_daemon::daemon::dedup::trigger_deduplicator::TriggerDeduplicator;
use sb_daemon::daemon::heartbeat_loop::{HeartbeatLoop, HeartbeatParts, IdentityActivity};
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::security::daemon_security_policy::DaemonSecurityPolicy;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_js::json::{Object, Value};
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_replay::TempDir;
use sb_rt::Emit;

use crate::common::world::{Tasks, Trace};

pub const INTERVAL_MS: f64 = 60_000.0;
pub const DAY_MS: f64 = 86_400_000.0;

// ---- the logger ------------------------------------------------------------------------------

thread_local! {
    static LOG: RefCell<String> = const { RefCell::new(String::new()) };
}

/// The process has one logger; its console writes on the caller's thread, so each case, which
/// has a thread of its own, sees its own lines.
struct Capture;

impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        LOG.with_borrow_mut(|log| log.push_str(&String::from_utf8_lossy(bytes)));
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn logger() {
    static MADE: OnceLock<()> = OnceLock::new();
    MADE.get_or_init(|| {
        let file = format!(
            "{}/heartbeat-{}.log",
            env!("CARGO_TARGET_TMPDIR"),
            std::process::id()
        );
        sb_log::logger::create_logger_with_console("debug", &file, Box::new(Capture)).unwrap();
    });
}

/// `logger.<level>.mockClear()`, for all levels.
pub fn clear_log() {
    LOG.with_borrow_mut(String::clear);
}

/// The lines of one level: the message, then its members as JSON.
pub fn logged(level: &str) -> Vec<String> {
    let marker = format!("m{level}\u{1b}[39m] ");
    LOG.with_borrow(|log| {
        log.lines()
            .filter_map(|line| line.split_once(&marker).map(|(_, rest)| rest.to_owned()))
            .collect()
    })
}

// ---- events, activity, budget ----------------------------------------------------------------

/// What the loop emitted, in order.
#[derive(Default)]
pub struct Events(pub RefCell<Vec<DaemonEvent>>);

impl Emit<DaemonEvent> for Events {
    fn emit(&self, event: &DaemonEvent) {
        self.0.borrow_mut().push(event.clone());
    }
}

impl Events {
    pub fn named(&self, name: &str) -> Vec<DaemonEvent> {
        self.0
            .borrow()
            .iter()
            .filter(|e| sb_rt::Event::name(*e) == name)
            .cloned()
            .collect()
    }

    pub fn fired(&self) -> Vec<TriggerFiredEvent> {
        self.0
            .borrow()
            .iter()
            .filter_map(|e| match e {
                DaemonEvent::DaemonTriggerFired(fired) => Some(fired.clone()),
                _ => None,
            })
            .collect()
    }

    /// (source, usedUsd, limitUsd) of each `daemon:budget_exceeded`.
    pub fn exceeded(&self) -> Vec<(Option<String>, f64, f64)> {
        self.0
            .borrow()
            .iter()
            .filter_map(|e| match e {
                DaemonEvent::DaemonBudgetExceeded(x) => {
                    Some((x.source.clone(), x.used_usd, x.limit_usd))
                }
                _ => None,
            })
            .collect()
    }

    /// (pct, limitUsd) of each `daemon:budget_warning`.
    pub fn warnings(&self) -> Vec<(f64, f64)> {
        self.0
            .borrow()
            .iter()
            .filter_map(|e| match e {
                DaemonEvent::DaemonBudgetWarning(x) => Some((x.pct, x.limit_usd)),
                _ => None,
            })
            .collect()
    }
}

#[derive(Default)]
pub struct Activity(pub Cell<u32>);

impl IdentityActivity for Activity {
    fn record_activity(&self) -> Result<(), AppError> {
        self.0.set(self.0.get() + 1);
        Ok(())
    }
}

/// The tracker's storage: the spend of the window is what a case says it is.
#[derive(Default)]
pub struct Money {
    pub used_usd: Cell<f64>,
    /// How often the usage was asked for.
    pub reads: Cell<u32>,
    /// Runs once, at the next reading of the usage.
    pub on_read: RefCell<Option<Box<dyn FnOnce()>>>,
}

impl TrackerStorage for Money {
    fn insert_budget_entry(&self, _: TrackerEntry) -> Result<(), AppError> {
        Ok(())
    }
    fn sum_budget_since(&self, _: f64) -> Result<f64, AppError> {
        self.reads.set(self.reads.get() + 1);
        let hook = self.on_read.borrow_mut().take();
        if let Some(hook) = hook {
            hook();
        }
        Ok(self.used_usd.get())
    }
    fn sum_budget_for_source(&self, _: &str, since: f64) -> Result<f64, AppError> {
        self.sum_budget_since(since)
    }
    fn set_daemon_state(&self, _: &str, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn get_daemon_state(&self, _: &str) -> Result<Option<String>, AppError> {
        Ok(None)
    }
}

// ---- the unified budget ----------------------------------------------------------------------

/// `makeBudgetStorage()`.
#[derive(Default)]
pub struct Wallet {
    entries: RefCell<Vec<BudgetEntry>>,
    config: RefCell<Object>,
    held: RefCell<Vec<ReservationRow>>,
}

impl Wallet {
    fn sum(&self, since: f64, keep: impl Fn(&BudgetEntry) -> bool) -> f64 {
        self.entries
            .borrow()
            .iter()
            .filter(|e| e.timestamp >= since && keep(e))
            .fold(0.0, |sum, e| sum + e.cost_usd)
    }
}

impl BudgetConfigStorage for Wallet {
    fn set_budget_config(&self, key: &str, value: &str) -> Result<(), AppError> {
        self.config.borrow_mut().insert(key, value);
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
            upsert: true,
            list: true,
            ..StorageCapabilities::default()
        }
    }
    fn budget_transaction(
        &self,
        work: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        work()
    }
    fn insert_budget_entry(&self, entry: BudgetEntry) -> Result<(), AppError> {
        self.entries.borrow_mut().push(entry);
        Ok(())
    }
    fn insert_budget_entry_with_source(&self, entry: BudgetEntry) -> Result<(), AppError> {
        self.entries.borrow_mut().push(entry);
        Ok(())
    }
    fn sum_budget_since(&self, since: f64) -> Result<f64, AppError> {
        Ok(self.sum(since, |_| true))
    }
    fn sum_budget_by_source(&self, since: f64) -> Result<Object, AppError> {
        let mut out = Object::new();
        for entry in self
            .entries
            .borrow()
            .iter()
            .filter(|e| e.timestamp >= since)
        {
            let before = match out.get(entry.source.as_str()) {
                Some(Value::Number(n)) => *n,
                _ => 0.0,
            };
            out.insert(
                entry.source.as_str(),
                Value::Number(before + entry.cost_usd),
            );
        }
        Ok(out)
    }
    fn sum_budget_for_source(&self, source: &str, since: f64) -> Result<f64, AppError> {
        Ok(self.sum(since, |e| e.source == source))
    }
    fn sum_budget_since_for_agent(&self, since: f64, agent: &str) -> Result<f64, AppError> {
        Ok(self.sum(since, |e| e.agent_id.as_deref() == Some(agent)))
    }
    fn get_daily_history(&self, _: f64) -> Result<Vec<DailyHistoryRow>, AppError> {
        Ok(Vec::new())
    }
    fn upsert_budget_reservation(&self, row: ReservationRow) -> Result<(), AppError> {
        let mut held = self.held.borrow_mut();
        held.retain(|known| known.id != row.id);
        held.push(row);
        Ok(())
    }
    fn charge_budget_reservation(&self, _: &str, _: f64, _: f64) -> Result<(), AppError> {
        unreachable!("the storage says it has no charge")
    }
    fn delete_budget_reservation(&self, _: &str) -> Result<(), AppError> {
        unreachable!("the storage says it has no delete")
    }
    fn reconcile_budget_reservation(&self, _: &str, _: f64) -> Result<bool, AppError> {
        unreachable!("the storage says it has no reconcile")
    }
    fn list_budget_reservations(&self) -> Result<Vec<ReservationRow>, AppError> {
        Ok(self.held.borrow().clone())
    }
    fn touch_budget_owner(&self, _: f64, _: &str, _: f64, _: &str) -> Result<(), AppError> {
        unreachable!("the storage says it has no owners")
    }
    fn list_budget_owners(&self) -> Result<Vec<OwnerRow>, AppError> {
        unreachable!("the storage says it has no owners")
    }
    fn prune_budget_owners(&self, _: f64) -> Result<(), AppError> {
        unreachable!("the storage says it has no owners")
    }
}

struct Silent;

impl BudgetEventBus for Silent {
    fn emit(&self, _: BudgetEvent) -> Result<(), AppError> {
        Ok(())
    }
}

/// `new UnifiedBudgetManager(makeBudgetStorage(), { emit: () => {} }, {})`.
pub fn unified() -> Rc<UnifiedBudgetManager> {
    Rc::new(UnifiedBudgetManager::new(
        Rc::new(Wallet::default()),
        Rc::new(Silent),
        Some(Rc::new(|_| None)),
        BudgetProcessOptions::default(),
    ))
}

pub fn daemon_sub_limit(manager: &UnifiedBudgetManager, usd: f64) {
    manager
        .update_config(&BudgetConfigUpdate {
            sub_limits: Some(SubLimitsUpdate {
                daemon_daily_usd: Some(usd),
                agent_default_usd: Some(5.0),
                verification_pct: Some(0.15),
            }),
            ..Default::default()
        })
        .unwrap();
}

pub fn daily_limit(manager: &UnifiedBudgetManager, usd: f64) {
    manager
        .update_config(&BudgetConfigUpdate {
            daily_limit_usd: Some(usd),
            ..Default::default()
        })
        .unwrap();
}

pub fn spend(manager: &UnifiedBudgetManager, usd: f64, source: BudgetSource, agent: Option<&str>) {
    let metadata = CostMetadata {
        agent_id: agent.map(str::to_owned),
        ..Default::default()
    };
    manager.record_cost(usd, source, &metadata).unwrap();
}

// ---- triggers --------------------------------------------------------------------------------

pub type Hook = RefCell<Option<Box<dyn Fn()>>>;

/// `makeTrigger()`.
pub struct Stub {
    pub name: String,
    pub description: String,
    pub kind: TriggerType,
    pub cooldown_seconds: Option<f64>,
    pub due: bool,
    /// How often `shouldFire`, `onFired` and `dispose` were called.
    pub asked: Cell<u32>,
    pub fired: Cell<u32>,
    pub disposed: Cell<u32>,
    pub disposable: bool,
    pub check_error: Option<&'static str>,
    pub fire_error: Option<&'static str>,
    pub on_fire: Hook,
    pub on_state: Hook,
}

impl Stub {
    pub fn new(name: &str, due: bool) -> Stub {
        Stub {
            name: name.to_owned(),
            description: format!("Trigger: {name}"),
            kind: TriggerType::Cron,
            cooldown_seconds: None,
            due,
            asked: Cell::new(0),
            fired: Cell::new(0),
            disposed: Cell::new(0),
            disposable: false,
            check_error: None,
            fire_error: None,
            on_fire: RefCell::new(None),
            on_state: RefCell::new(None),
        }
    }
}

impl ITrigger for Stub {
    fn metadata(&self) -> TriggerMetadata {
        TriggerMetadata {
            name: self.name.clone(),
            description: self.description.as_str().into(),
            r#type: self.kind,
            cooldown_seconds: self.cooldown_seconds,
        }
    }
    fn should_fire(&self, _: f64) -> Result<bool, AppError> {
        self.asked.set(self.asked.get() + 1);
        match self.check_error {
            Some(message) => Err(AppError::new(message)),
            None => Ok(self.due),
        }
    }
    fn on_fired(&self, _: f64) -> Result<(), AppError> {
        self.fired.set(self.fired.get() + 1);
        if let Some(hook) = self.on_fire.borrow().as_ref() {
            hook();
        }
        match self.fire_error {
            Some(message) => Err(AppError::new(message)),
            None => Ok(()),
        }
    }
    fn dispose(&self) -> Option<LocalFuture<'_, Result<(), AppError>>> {
        if !self.disposable {
            return None;
        }
        self.disposed.set(self.disposed.get() + 1);
        Some(Box::pin(std::future::ready(Ok(()))))
    }
    fn get_next_run(&self) -> Result<Option<f64>, AppError> {
        Ok(None)
    }
    fn get_state(&self) -> TriggerState {
        if let Some(hook) = self.on_state.borrow().as_ref() {
            hook();
        }
        TriggerState::Active
    }
}

// ---- the world of one case -------------------------------------------------------------------

/// The collaborators of `beforeEach`. A case changes them before it makes its loop.
pub struct Rig {
    pub config: DaemonConfig,
    pub registry: Rc<TriggerRegistry>,
    pub tasks: Rc<Tasks>,
    pub money: Rc<Money>,
    pub storage: Rc<DaemonStorage>,
    pub events: Rc<Events>,
    pub activity: Rc<Activity>,
    pub identity: bool,
    pub health: ProviderHealthRegistry,
    pub deduplicator: Option<Rc<TriggerDeduplicator>>,
    _dir: TempDir,
}

pub fn config() -> DaemonConfig {
    DaemonConfig {
        heartbeat: DaemonHeartbeatConfig {
            interval_ms: INTERVAL_MS,
            heartbeat_file: "HEARTBEAT.md".to_owned(),
            idle_pause: false,
        },
        security: DaemonSecurityConfig {
            approval_timeout_min: 30.0,
            auto_approve_tools: Vec::new(),
        },
        budget: DaemonBudgetConfig {
            daily_budget_usd: Some(10.0),
            warn_pct: 0.8,
            limit_scope: None,
        },
        backoff: DaemonBackoffConfig {
            base_cooldown_ms: 60_000.0,
            max_cooldown_ms: 3_600_000.0,
            failure_threshold: 3.0,
        },
        timezone: "UTC".to_owned(),
        triggers: DaemonTriggersConfig {
            webhook_secret: None,
            webhook_rate_limit: "10/min".to_owned(),
            dedup_window_ms: 300_000.0,
            default_debounce_ms: 500.0,
            checklist_morning_hour: 9.0,
            checklist_afternoon_hour: 14.0,
            checklist_evening_hour: 18.0,
        },
        trigger_fire_retention_days: 30.0,
    }
}

pub fn new_storage(dir: &TempDir) -> Rc<DaemonStorage> {
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = Rc::new(DaemonStorage::new(db, dir.join("daemon.db")));
    storage.initialize().unwrap();
    storage
}

impl Rig {
    pub fn new() -> Rig {
        logger();
        clear_log();
        let dir = TempDir::new().unwrap();
        let storage = new_storage(&dir);
        Rig {
            config: config(),
            registry: Rc::new(TriggerRegistry::new()),
            tasks: Rc::new(Tasks::new(Rc::new(Trace::default()))),
            money: Rc::default(),
            storage,
            events: Rc::default(),
            activity: Rc::default(),
            identity: true,
            health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Env::default()),
            deduplicator: None,
            _dir: dir,
        }
    }

    pub fn register(&self, stub: Stub) -> Rc<Stub> {
        let stub = Rc::new(stub);
        self.registry.register(stub.clone()).unwrap();
        stub
    }

    /// `makeTrigger(name, { shouldFire })`, registered.
    pub fn trigger(&self, name: &str, due: bool) -> Rc<Stub> {
        self.register(Stub::new(name, due))
    }

    pub fn queue(&self) -> Rc<ApprovalQueue> {
        Rc::new(ApprovalQueue::new(
            self.storage.clone(),
            self.config.security.approval_timeout_min,
            None,
        ))
    }

    pub fn parts(&self) -> HeartbeatParts {
        let queue = self.queue();
        HeartbeatParts {
            registry: self.registry.clone(),
            task_manager: self.tasks.clone() as Rc<dyn TaskControl>,
            budget_tracker: Rc::new(BudgetTracker::new(
                self.money.clone(),
                self.config.budget.clone(),
            )),
            security_policy: Rc::new(DaemonSecurityPolicy::new(
                Box::new(|_| Some(false)),
                queue.clone(),
                HashSet::new(),
                false,
            )),
            approval_queue: queue,
            storage: self.storage.clone(),
            identity_manager: self
                .identity
                .then(|| self.activity.clone() as Rc<dyn IdentityActivity>),
            event_bus: self.events.clone(),
            config: self.config.clone(),
            deduplicator: self.deduplicator.clone(),
            provider_health: self.health.clone(),
        }
    }

    /// `new HeartbeatLoop(...)`.
    pub fn heartbeat(&self) -> HeartbeatLoop {
        HeartbeatLoop::new(self.parts())
    }

    pub fn started(&self) -> HeartbeatLoop {
        let heartbeat = self.heartbeat();
        heartbeat.start().unwrap();
        heartbeat
    }

    /// The prompts of the submitted tasks.
    pub fn prompts(&self) -> Vec<String> {
        self.submits("prompt")
    }

    /// One member of every submit.
    pub fn submits(&self, key: &str) -> Vec<String> {
        self.tasks
            .trace
            .submits
            .borrow()
            .iter()
            .map(|submit| match submit {
                Value::Object(o) => o
                    .get(key)
                    .and_then(Value::as_str)
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default(),
                _ => panic!("not a submit"),
            })
            .collect()
    }

    pub fn submitted(&self) -> usize {
        self.tasks.trace.submits.borrow().len()
    }

    /// `_setTaskStatus`: no event.
    pub fn set_status(&self, id: &str, status: TaskStatus) {
        let mut known = self.tasks.known.borrow_mut();
        known.iter_mut().find(|t| *t.id == *id).unwrap().status = status;
    }

    /// Runs a statement on `daemon.db`.
    pub fn sql(&self, sql: &'static str) {
        let connection = self.storage.get_database().unwrap();
        self.storage
            .db()
            .with(&connection, move |c| sb_sqlite::exec(c, sql))
            .unwrap();
    }

    pub fn rows(&self, sql: &'static str) -> Vec<Object> {
        let connection = self.storage.get_database().unwrap();
        self.storage
            .db()
            .with(&connection, move |c| sb_sqlite::all(c, sql, &[]))
            .unwrap()
    }

    /// The fire history, a row as `(name, result, duration, task id, timestamp)`.
    pub fn history(&self) -> Vec<FireRow> {
        let text = |row: &Object, key: &str| {
            row.get(key)
                .and_then(Value::as_str)
                .map(|s| s.to_string_lossy())
        };
        self.rows("SELECT * FROM trigger_fire_history ORDER BY id")
            .iter()
            .map(|row| FireRow {
                trigger_name: text(row, "trigger_name").unwrap(),
                result: text(row, "result").unwrap(),
                duration_ms: row.get("duration_ms").and_then(Value::as_number),
                task_id: text(row, "task_id"),
                timestamp: row.get("timestamp").and_then(Value::as_number).unwrap(),
            })
            .collect()
    }
}

#[derive(Debug)]
pub struct FireRow {
    pub trigger_name: String,
    pub result: String,
    pub duration_ms: Option<f64>,
    pub task_id: Option<String>,
    pub timestamp: f64,
}

/// `vi.advanceTimersByTimeAsync(ms)`: virtual time moves only when nothing can run, so every
/// timer on the way rings at its own time.
pub async fn advance(ms: f64) {
    sb_rt::sleep(ms).await;
}
