//! Replays the cases recorded from the TypeScript original by
//! `rust/fixtures/sb-budget/record.ts`; the storage, bus, provider and ledger mocks here are the
//! script's. One test, since the logger's ring buffer is the process's.
#![allow(clippy::unwrap_used, clippy::string_slice)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use sb_budget::agents::providers::billed_call::{
    AskedModel, OwnerlessBilling, ProviderCallBilling, ProviderUsageLedger, RunBilling,
    ServedReply, ServedUsage, ServedUsageSink, billed_chat, billed_stream_or_chat_text,
    install_provider_usage_ledger, report_failed_call_usage, report_served_usage,
};
use sb_budget::agents::providers::lost_usage::{LostUsage, forget_billed_usage, merge_token_usage};
use sb_budget::budget::budget_config_store::{
    BudgetConfigStorage, BudgetConfigStore, BudgetConfigUpdate, EnvLookup, SubLimitsUpdate,
};
use sb_budget::budget::budget_types::{
    BudgetSnapshot, BudgetSource, BudgetUsage, CostMetadata, UnifiedBudgetConfig, to_budget_usage,
};
use sb_budget::budget::owner::OwnerRow;
use sb_budget::budget::reservations::ReservationRow;
use sb_budget::budget::unified_budget_manager::*;
use sb_budget::campaign::campaign_billing::{campaign_billing, for_campaign};
use sb_budget::daemon::budget::budget_tracker::{
    BudgetTracker, CostOptions, TrackerEntry, TrackerStorage,
};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ProviderServedBy, StopReason,
    StreamCallback, TokenUsage, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::config::subsystem_config_types::{DaemonBudgetConfig, DaemonBudgetScope};
use sb_contracts::{AppError, CarriedUsage, LostUsagePart};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, assert_replay, number};

const T0: f64 = 1_800_000_000_000.0;

// ─── values ──────────────────────────────────────────────────────────────────

#[cfg(unix)]
fn other_pid() -> u32 {
    std::os::unix::process::parent_id()
}

/// The standard library names no parent here: a child that waits on a pipe of this process,
/// and so ends with it, is the other process that is running.
#[cfg(not(unix))]
fn other_pid() -> u32 {
    static OTHER: std::sync::OnceLock<std::process::Child> = std::sync::OnceLock::new();
    OTHER
        .get_or_init(|| {
            std::process::Command::new("cmd")
                .args(["/d", "/c", "pause"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .id()
}

fn parent_id() -> f64 {
    f64::from(other_pid())
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    let mut o = Object::new();
    for (k, v) in pairs {
        if v != Value::Undefined {
            o.insert(k, v);
        }
    }
    Value::Object(o)
}

fn num(n: f64) -> Value {
    if n == parent_id() {
        return "PPID".into();
    }
    number(n)
}

fn opt_num(n: Option<f64>) -> Value {
    n.map_or(Value::Undefined, num)
}

fn null_num(n: Option<f64>) -> Value {
    n.map_or(Value::Null, num)
}

fn opt_str(s: Option<&str>) -> Value {
    s.map_or(Value::Undefined, Value::from)
}

fn null_str(s: Option<&str>) -> Value {
    s.map_or(Value::Null, Value::from)
}

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|v| **v != Value::Null)
}

fn text(v: &Value, key: &str) -> Option<String> {
    get(v, key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
}

fn float(v: &Value, key: &str) -> Option<f64> {
    get(v, key).map(|v| match v.as_str() {
        Some(s) if s.to_string_lossy() == "PPID" => parent_id(),
        _ => sb_replay::to_number(v),
    })
}

fn flag(v: &Value, key: &str) -> bool {
    v.get(key) == Some(&Value::Bool(true))
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    match v.get(key).and_then(Value::as_array) {
        Some(items) => items,
        None => &[],
    }
}

fn strings(v: &Value, key: &str) -> Object {
    match v.get(key) {
        Some(Value::Object(o)) => o.clone(),
        _ => Object::new(),
    }
}

fn source(s: &str) -> BudgetSource {
    match s {
        "daemon" => BudgetSource::Daemon,
        "agent" => BudgetSource::Agent,
        "chat" => BudgetSource::Chat,
        _ => BudgetSource::Verification,
    }
}

// ─── the trace ───────────────────────────────────────────────────────────────

#[derive(Default)]
struct Trace {
    events: RefCell<Vec<Value>>,
    start: Cell<f64>,
    marks: Cell<u64>,
    mark: RefCell<String>,
}

impl Trace {
    fn skip_logs(&self) {
        self.marks.set(self.marks.get() + 1);
        let mark = format!("--mark {}", self.marks.get());
        let logger = sb_log::get_logger_safe();
        logger.debug(mark.as_str(), None).unwrap();
        *self.mark.borrow_mut() = mark;
    }

    fn logs(&self) {
        let all = sb_log::logger::get_log_ring_buffer();
        let mark = self.mark.borrow().clone();
        let from = all
            .iter()
            .rposition(|e| e.message.to_string_lossy() == mark)
            .map_or(0, |i| i + 1);
        for entry in &all[from..] {
            let level = format!("{:?}", entry.level).to_lowercase();
            let mut line = vec![
                "log".into(),
                level.into(),
                Value::String(entry.message.clone()),
            ];
            line.push(
                entry
                    .meta
                    .clone()
                    .map_or(Value::Null, |m| without_stack(Value::Object(m))),
            );
            self.events.borrow_mut().push(Value::Array(line));
        }
        self.skip_logs();
    }

    fn call(&self, name: &str, args: Vec<Value>) {
        self.logs();
        let mut line = vec![Value::from(name)];
        line.extend(args);
        self.events.borrow_mut().push(Value::Array(line));
    }

    fn push(&self, v: Value) {
        self.events.borrow_mut().push(v);
    }

    fn rel(&self, t: f64) -> Value {
        num(t - self.start.get())
    }

    fn take(&self) -> Value {
        Value::Array(std::mem::take(&mut *self.events.borrow_mut()))
    }
}

/// The recording writes an error as its name and message, and `ProviderResponse`'s usage fields
/// as the original's objects have them.
fn without_stack(v: Value) -> Value {
    match &v {
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(k, _)| {
                    let k = k.to_string_lossy();
                    k != "stack" && k != "service"
                })
                .map(|(k, v)| (k.clone(), without_stack(v.clone())))
                .collect(),
        ),
        Value::Number(n) => num(*n),
        _ => v.clone(),
    }
}

// ─── the storage mock ────────────────────────────────────────────────────────

#[derive(Clone)]
struct Entry {
    cost: f64,
    timestamp: f64,
    source: Option<String>,
    agent: Option<String>,
}

struct Mock {
    trace: Rc<Trace>,
    config: RefCell<Object>,
    entries: RefCell<Vec<Entry>>,
    reservations: RefCell<Vec<ReservationRow>>,
    owners: RefCell<Vec<OwnerRow>>,
    faults: RefCell<HashMap<String, String>>,
    seq: Cell<f64>,
    caps: StorageCapabilities,
}

impl Mock {
    fn new(trace: Rc<Trace>, config: Object, caps: StorageCapabilities) -> Self {
        Self {
            trace,
            config: RefCell::new(config),
            entries: RefCell::default(),
            reservations: RefCell::default(),
            owners: RefCell::default(),
            faults: RefCell::default(),
            seq: Cell::new(10.0),
            caps,
        }
    }

    fn enter(&self, name: &str, args: Vec<Value>) -> Result<(), AppError> {
        self.trace.call(name, args);
        match self.faults.borrow_mut().remove(name) {
            Some(message) => Err(AppError::new(message)),
            None => Ok(()),
        }
    }

    fn sum(&self, from: f64, keep: impl Fn(&Entry) -> bool) -> f64 {
        self.entries
            .borrow()
            .iter()
            .filter(|e| e.timestamp >= from && keep(e))
            .fold(0.0, |s, e| s + e.cost)
    }

    fn next_seq(&self) -> f64 {
        self.seq.set(self.seq.get() + 1.0);
        self.seq.get()
    }

    fn entry_value(&self, e: &BudgetEntry) -> Value {
        obj(vec![
            ("costUsd", num(e.cost_usd)),
            ("model", opt_str(e.model.as_deref())),
            ("tokensIn", opt_num(e.tokens_in)),
            ("tokensOut", opt_num(e.tokens_out)),
            ("triggerName", opt_str(e.trigger_name.as_deref())),
            ("timestamp", self.trace.rel(e.timestamp)),
            ("source", e.source.as_str().into()),
            ("agentId", opt_str(e.agent_id.as_deref())),
            ("taskId", opt_str(e.task_id.as_deref())),
            ("campaignId", opt_str(e.campaign_id.as_deref())),
        ])
    }

    fn keep(&self, e: BudgetEntry) {
        self.entries.borrow_mut().push(Entry {
            cost: e.cost_usd,
            timestamp: e.timestamp,
            source: Some(e.source),
            agent: e.agent_id,
        });
    }
}

impl BudgetConfigStorage for Mock {
    fn set_budget_config(&self, key: &str, value: &str) -> Result<(), AppError> {
        self.enter("setBudgetConfig", vec![key.into(), value.into()])?;
        self.config.borrow_mut().insert(key, value);
        Ok(())
    }

    fn get_all_budget_config(&self) -> Result<Object, AppError> {
        self.enter("getAllBudgetConfig", Vec::new())?;
        Ok(self.config.borrow().clone())
    }
}

impl BudgetStorage for Mock {
    fn capabilities(&self) -> StorageCapabilities {
        self.caps
    }

    fn budget_transaction(
        &self,
        work: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        self.enter("budgetTransaction", Vec::new())?;
        let saved = (
            self.entries.borrow().clone(),
            self.reservations.borrow().clone(),
        );
        let done = work().and_then(|()| self.enter("commit", Vec::new()));
        if done.is_err() {
            *self.entries.borrow_mut() = saved.0;
            *self.reservations.borrow_mut() = saved.1;
            self.trace.call("rollback", Vec::new());
        }
        done
    }

    fn insert_budget_entry(&self, entry: BudgetEntry) -> Result<(), AppError> {
        let v = self.entry_value(&entry);
        self.enter("insertBudgetEntry", vec![v])?;
        self.keep(entry);
        Ok(())
    }

    fn insert_budget_entry_with_source(&self, entry: BudgetEntry) -> Result<(), AppError> {
        let v = self.entry_value(&entry);
        self.enter("insertBudgetEntryWithSource", vec![v])?;
        self.keep(entry);
        Ok(())
    }

    fn sum_budget_since(&self, from: f64) -> Result<f64, AppError> {
        self.enter("sumBudgetSince", vec![self.trace.rel(from)])?;
        Ok(self.sum(from, |_| true))
    }

    fn sum_budget_by_source(&self, from: f64) -> Result<Object, AppError> {
        self.enter("sumBudgetBySource", vec![self.trace.rel(from)])?;
        let mut by_source = Object::new();
        for e in self.entries.borrow().iter().filter(|e| e.timestamp >= from) {
            let key = e.source.clone().unwrap_or_else(|| "daemon".to_owned());
            let had = match by_source.get(key.as_str()) {
                Some(Value::Number(n)) => *n,
                _ => 0.0,
            };
            by_source.insert(key, Value::Number(had + e.cost));
        }
        Ok(by_source)
    }

    fn sum_budget_for_source(&self, source: &str, from: f64) -> Result<f64, AppError> {
        self.enter(
            "sumBudgetForSource",
            vec![source.into(), self.trace.rel(from)],
        )?;
        Ok(self.sum(from, |e| e.source.as_deref().unwrap_or("daemon") == source))
    }

    fn sum_budget_since_for_agent(&self, from: f64, agent: &str) -> Result<f64, AppError> {
        self.enter(
            "sumBudgetSinceForAgent",
            vec![self.trace.rel(from), agent.into()],
        )?;
        Ok(self.sum(from, |e| e.agent.as_deref() == Some(agent)))
    }

    fn get_daily_history(&self, from: f64) -> Result<Vec<DailyHistoryRow>, AppError> {
        self.enter("getDailyHistory", vec![self.trace.rel(from)])?;
        Ok(self
            .entries
            .borrow()
            .iter()
            .filter(|e| e.timestamp >= from)
            .enumerate()
            .map(|(i, e)| DailyHistoryRow {
                day: format!("day-{}", i % 3),
                source: if i % 5 == 4 {
                    Some("other".to_owned())
                } else {
                    e.source.clone()
                },
                total: e.cost,
            })
            .collect())
    }

    fn upsert_budget_reservation(&self, mut row: ReservationRow) -> Result<(), AppError> {
        let v = obj(vec![
            ("id", row.id.as_str().into()),
            ("source", row.source.as_str().into()),
            ("sourceId", null_str(row.source_id.as_deref())),
            ("estimateUsd", num(row.estimate_usd)),
            ("chargedUsd", num(row.charged_usd)),
            ("ownerPid", num(row.owner_pid)),
            ("ownerGeneration", opt_str(row.owner_generation.as_deref())),
            ("ownerHost", opt_str(row.owner_host.as_deref())),
            ("createdAt", self.trace.rel(row.created_at)),
            ("lastActivityAt", null_num(row.last_activity_at)),
        ]);
        self.enter("upsertBudgetReservation", vec![v])?;
        row.claim_seq = Some(self.next_seq());
        self.reservations.borrow_mut().push(row);
        Ok(())
    }

    fn charge_budget_reservation(&self, id: &str, charged: f64, at: f64) -> Result<(), AppError> {
        self.enter(
            "chargeBudgetReservation",
            vec![id.into(), num(charged), self.trace.rel(at)],
        )?;
        if let Some(row) = self
            .reservations
            .borrow_mut()
            .iter_mut()
            .find(|r| r.id == id)
        {
            row.charged_usd = charged;
            row.last_activity_at = Some(at);
        }
        Ok(())
    }

    fn delete_budget_reservation(&self, id: &str) -> Result<(), AppError> {
        self.enter("deleteBudgetReservation", vec![id.into()])?;
        let mut rows = self.reservations.borrow_mut();
        if let Some(at) = rows.iter().position(|r| r.id == id) {
            rows.remove(at);
        }
        Ok(())
    }

    fn reconcile_budget_reservation(&self, id: &str, at: f64) -> Result<bool, AppError> {
        self.enter(
            "reconcileBudgetReservation",
            vec![id.into(), self.trace.rel(at)],
        )?;
        let mut rows = self.reservations.borrow_mut();
        match rows.iter_mut().find(|r| r.id == id) {
            Some(row) if row.reconciled_at.is_none() => {
                row.reconciled_at = Some(at);
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn list_budget_reservations(&self) -> Result<Vec<ReservationRow>, AppError> {
        self.enter("listBudgetReservations", Vec::new())?;
        Ok(self.reservations.borrow().clone())
    }

    fn touch_budget_owner(
        &self,
        pid: f64,
        generation: &str,
        at: f64,
        host: &str,
    ) -> Result<(), AppError> {
        self.enter(
            "touchBudgetOwner",
            vec![num(pid), generation.into(), self.trace.rel(at), host.into()],
        )?;
        let known = self
            .owners
            .borrow()
            .iter()
            .position(|o| o.owner_pid == pid && o.owner_host.as_deref().unwrap_or("") == host);
        match known {
            None => {
                let seq = self.next_seq();
                self.owners.borrow_mut().push(OwnerRow {
                    owner_pid: pid,
                    owner_generation: generation.to_owned(),
                    heartbeat_at: at,
                    registered_at: Some(at),
                    registered_seq: Some(seq),
                    owner_host: Some(host.to_owned()),
                });
            }
            Some(i) => {
                let replaced = self.owners.borrow()[i].owner_generation != generation;
                let seq = replaced.then(|| self.next_seq());
                let mut owners = self.owners.borrow_mut();
                let o = &mut owners[i];
                if let Some(seq) = seq {
                    o.owner_generation = generation.to_owned();
                    o.registered_at = Some(at);
                    o.registered_seq = Some(seq);
                }
                o.heartbeat_at = at;
            }
        }
        Ok(())
    }

    fn list_budget_owners(&self) -> Result<Vec<OwnerRow>, AppError> {
        self.enter("listBudgetOwners", Vec::new())?;
        Ok(self.owners.borrow().clone())
    }

    fn prune_budget_owners(&self, before: f64) -> Result<(), AppError> {
        self.enter("pruneBudgetOwners", vec![self.trace.rel(before)])
    }
}

// ─── results as the original writes them ─────────────────────────────────────

fn config_value(c: &UnifiedBudgetConfig) -> Value {
    obj(vec![
        ("dailyLimitUsd", num(c.daily_limit_usd)),
        ("monthlyLimitUsd", num(c.monthly_limit_usd)),
        ("warnPct", num(c.warn_pct)),
        (
            "subLimits",
            obj(vec![
                ("daemonDailyUsd", num(c.sub_limits.daemon_daily_usd)),
                ("agentDefaultUsd", num(c.sub_limits.agent_default_usd)),
                ("verificationPct", num(c.sub_limits.verification_pct)),
            ]),
        ),
        (
            "interactiveTokenBudget",
            opt_num(c.interactive_token_budget),
        ),
        ("taskReservationUsd", opt_num(c.task_reservation_usd)),
    ])
}

fn usage_value(u: &BudgetUsage) -> Value {
    obj(vec![
        ("usedUsd", num(u.used_usd)),
        ("limitUsd", num(u.limit_usd)),
        ("pct", num(u.pct)),
    ])
}

fn record(o: &Object) -> Value {
    without_stack(Value::Object(o.clone()))
}

fn snapshot_value(s: &BudgetSnapshot) -> Value {
    let e = s.estimates.as_ref().unwrap();
    obj(vec![
        (
            "estimates",
            obj(vec![
                ("kind", "estimate".into()),
                ("outstandingUsd", num(e.outstanding_usd)),
                ("reconciledUsd", num(e.reconciled_usd)),
                ("bySource", record(&e.by_source)),
                ("byAgent", record(&e.by_agent)),
            ]),
        ),
        (
            "global",
            obj(vec![
                ("daily", usage_value(&s.global.daily)),
                ("monthly", usage_value(&s.global.monthly)),
            ]),
        ),
        (
            "breakdown",
            obj(vec![
                ("daemon", num(s.breakdown.daemon)),
                ("agents", num(s.breakdown.agents)),
                ("chat", num(s.breakdown.chat)),
                ("verification", num(s.breakdown.verification)),
            ]),
        ),
        (
            "subLimitStatus",
            obj(vec![
                ("daemonExceeded", s.sub_limit_status.daemon_exceeded.into()),
                ("agentExceeded", record(&s.sub_limit_status.agent_exceeded)),
            ]),
        ),
    ])
}

fn attempt<E: std::fmt::Display>(result: Result<Value, E>) -> Value {
    match result {
        Ok(v) => obj(vec![("ok", v)]),
        Err(e) => obj(vec![("err", e.to_string().into())]),
    }
}

struct Bus(Rc<Trace>);

impl BudgetEventBus for Bus {
    fn emit(&self, event: BudgetEvent) -> Result<(), AppError> {
        let (name, payload) = match event {
            BudgetEvent::Exceeded(e) => (
                "budget:exceeded",
                obj(vec![
                    ("source", e.source.into()),
                    ("pct", num(e.pct)),
                    ("usedUsd", num(e.used_usd)),
                    ("limitUsd", num(e.limit_usd)),
                    ("isGlobal", e.is_global.into()),
                ]),
            ),
            BudgetEvent::Warning(e) => (
                "budget:warning",
                obj(vec![
                    ("source", e.source.into()),
                    ("pct", num(e.pct)),
                    ("usedUsd", num(e.used_usd)),
                    ("limitUsd", num(e.limit_usd)),
                ]),
            ),
            BudgetEvent::ConfigUpdated(c) => (
                "budget:config_updated",
                obj(vec![("config", config_value(&c))]),
            ),
        };
        self.0.call("emit", vec![name.into(), payload]);
        Ok(())
    }
}

fn env_of(o: Object) -> EnvLookup {
    Rc::new(move |name| {
        o.get(name)
            .and_then(Value::as_str)
            .map(|s| s.to_string_lossy())
    })
}

fn update_of(v: &Value) -> BudgetConfigUpdate {
    BudgetConfigUpdate {
        daily_limit_usd: float(v, "dailyLimitUsd"),
        monthly_limit_usd: float(v, "monthlyLimitUsd"),
        warn_pct: float(v, "warnPct"),
        sub_limits: get(v, "subLimits").map(|s| SubLimitsUpdate {
            daemon_daily_usd: float(s, "daemonDailyUsd"),
            agent_default_usd: float(s, "agentDefaultUsd"),
            verification_pct: float(s, "verificationPct"),
        }),
        interactive_token_budget: float(v, "interactiveTokenBudget"),
        task_reservation_usd: float(v, "taskReservationUsd"),
    }
}

async fn advance(mut ms: f64) {
    while ms > 0.0 {
        let step = ms.min(1_000_000_000.0);
        sb_rt::sleep(step).await;
        ms -= step;
    }
}

// ─── the manager ─────────────────────────────────────────────────────────────

fn capabilities(absent: &[Value]) -> StorageCapabilities {
    let has = |name: &str| {
        !absent
            .iter()
            .any(|v| v.as_str().is_some_and(|s| s.to_string_lossy() == name))
    };
    StorageCapabilities {
        transaction: has("budgetTransaction"),
        insert_with_source: has("insertBudgetEntryWithSource"),
        upsert: has("upsertBudgetReservation"),
        charge: has("chargeBudgetReservation"),
        delete: has("deleteBudgetReservation"),
        list: has("listBudgetReservations"),
        reconcile: has("reconcileBudgetReservation"),
        touch_owner: has("touchBudgetOwner"),
        list_owners: has("listBudgetOwners"),
        prune_owners: has("pruneBudgetOwners"),
    }
}

async fn manager_case(input: Value, trace: Rc<Trace>) -> Value {
    let t0 = sb_rt::date_now();
    trace.start.set(t0);
    let at = |offset: f64| if offset == -T0 { 0.0 } else { t0 + offset };
    let mock = Rc::new(Mock::new(
        trace.clone(),
        strings(&input, "config"),
        capabilities(list(&input, "absent")),
    ));
    for r in list(&input, "foreign") {
        mock.reservations.borrow_mut().push(ReservationRow {
            id: text(r, "id").unwrap(),
            source: text(r, "source").unwrap(),
            source_id: text(r, "sourceId"),
            estimate_usd: float(r, "estimateUsd").unwrap(),
            charged_usd: float(r, "chargedUsd").unwrap(),
            owner_pid: float(r, "ownerPid").unwrap(),
            owner_generation: text(r, "ownerGeneration"),
            owner_host: text(r, "ownerHost"),
            created_at: at(float(r, "createdAt").unwrap()),
            claim_seq: float(r, "claimSeq"),
            last_activity_at: float(r, "lastActivityAt").map(at),
            reconciled_at: float(r, "reconciledAt").map(at),
        });
    }
    for o in list(&input, "owners") {
        mock.owners.borrow_mut().push(OwnerRow {
            owner_pid: float(o, "ownerPid").unwrap(),
            owner_generation: text(o, "ownerGeneration").unwrap(),
            heartbeat_at: at(float(o, "heartbeatAt").unwrap()),
            registered_at: float(o, "registeredAt").map(at),
            registered_seq: float(o, "registeredSeq"),
            owner_host: text(o, "ownerHost"),
        });
    }
    let manager = UnifiedBudgetManager::new(
        mock.clone(),
        Rc::new(Bus(trace.clone())),
        Some(env_of(strings(&input, "env"))),
        BudgetProcessOptions {
            identity: Some(BudgetProcessIdentity {
                pid: 1_000_000_000.0,
                generation: "gen-self".to_owned(),
                host: Some("here".to_owned()),
            }),
            is_owner_alive: None,
        },
    );
    let first = {
        let trace = trace.clone();
        Rc::new(move |c: &UnifiedBudgetConfig| {
            trace.call("listener", vec![num(c.daily_limit_usd)]);
            Ok(())
        }) as BudgetConfigListener
    };
    let _first = manager.on_config_updated(first);
    let unsubscribe: Rc<RefCell<Unsubscribe<'_>>> = Rc::default();
    let again = Rc::new(Cell::new(false));
    let second = {
        let trace = trace.clone();
        let again = again.clone();
        Rc::new(move |_: &UnifiedBudgetConfig| {
            trace.call("second listener", Vec::new());
            again.set(true);
            Err(AppError::new("listener"))
        }) as BudgetConfigListener
    };
    *unsubscribe.borrow_mut() = Some(manager.on_config_updated(second));

    let mut ids: Vec<String> = Vec::new();
    for step in list(&input, "steps") {
        let kind = text(step, "kind").unwrap();
        let index = float(step, "ref").unwrap() as usize;
        let with_ref = flag(step, "withRef");
        let reference = with_ref
            .then(|| {
                ids.get(index)
                    .cloned()
                    .or_else(|| (index == 3).then(|| "foreign-0".to_owned()))
            })
            .flatten();
        let ignore = reference.as_deref().filter(|_| flag(step, "ignore"));
        let opts = BudgetGateOptions {
            ignore_reservation_id: ignore,
        };
        let amount = float(step, "amount").unwrap();
        let src = source(&text(step, "source").unwrap());
        let sid = text(step, "sourceId");
        let sid = sid.as_deref();
        let ok = |v: Value| Ok::<Value, BudgetError>(v);
        let result: Result<Value, BudgetError> = match kind.as_str() {
            "reserve" => manager.reserve(amount, src, sid).map(|id| {
                ids.push(id.clone());
                id.into()
            }),
            "reserveIfAffordable" => {
                let id = manager.reserve_if_affordable(amount, src, sid);
                ids.extend(id.clone());
                ok(opt_str(id.as_deref()))
            }
            "release" => {
                manager.release(reference.as_deref().unwrap_or("nothing"));
                ok(Value::Undefined)
            }
            "recordCost" => manager
                .record_cost(
                    amount,
                    src,
                    &CostMetadata {
                        model: Some("m".to_owned()),
                        tokens_in: Some(3.0),
                        agent_id: text(step, "agentId"),
                        reservation_id: reference.clone(),
                        task_id: with_ref.then(|| "task-1".to_owned()),
                        ..CostMetadata::default()
                    },
                )
                .map(|()| Value::Undefined),
            "canSpend" => manager.can_spend(amount, src, sid, opts).map(Value::Bool),
            "isGlobalExceeded" => manager.is_global_exceeded(opts).map(Value::Bool),
            "isSourceExceeded" => manager.is_source_exceeded(src, sid, opts).map(Value::Bool),
            "outstandingUsd" => manager
                .outstanding_usd(OutstandingFilter {
                    source: with_ref.then_some(src),
                    source_id: sid,
                    ignore_reservation_id: ignore,
                    since: float(step, "since").map(|s| sb_rt::date_now() + s),
                })
                .map(num),
            "reconcile" => manager.reconcile_orphaned_reservations().map(|r| {
                obj(vec![
                    ("orphans", num(r.orphans as f64)),
                    ("bookedUsd", num(r.booked_usd)),
                    ("estimatedUsd", opt_num(r.estimated_usd)),
                ])
            }),
            "getSnapshot" => manager.get_snapshot().map(|s| snapshot_value(&s)),
            "getDailyHistory" => manager.get_daily_history(index as f64 + 1.0).map(|h| {
                Value::Array(
                    h.iter()
                        .map(|e| {
                            obj(vec![
                                ("date", e.date.as_str().into()),
                                ("daemon", num(e.daemon)),
                                ("agents", num(e.agents)),
                                ("chat", num(e.chat)),
                                ("verification", num(e.verification)),
                                ("total", num(e.total)),
                            ])
                        })
                        .collect(),
                )
            }),
            "updateConfig" => manager
                .update_config(&update_of(step.get("update").unwrap()))
                .map(|()| Value::Undefined),
            "checkAndEmitEvents" => manager.check_and_emit_events().map(|()| Value::Undefined),
            "getTaskReservationUsd" => manager.get_task_reservation_usd().map(num),
            "getConfig" => manager.get_config().map(|c| config_value(&c)),
            "advance" => {
                advance(float(step, "advance").unwrap()).await;
                ok(Value::Undefined)
            }
            "fault" => {
                let fault = text(step, "fault").unwrap();
                mock.faults
                    .borrow_mut()
                    .insert(fault.clone(), format!("{fault} failed"));
                ok(Value::Undefined)
            }
            _ => {
                manager.heartbeat();
                ok(Value::Undefined)
            }
        };
        // The second listener takes itself off the first time it is reached.
        if again.replace(false)
            && let Some(off) = unsubscribe.borrow_mut().take()
        {
            off();
        }
        let result = attempt(result);
        trace.logs();
        trace.push(Value::Array(vec![
            "=".into(),
            kind.as_str().into(),
            result,
            num(manager.reservation_count() as f64),
        ]));
    }
    name_ids(trace.take())
}

type Unsubscribe<'a> = Option<Box<dyn Fn() + 'a>>;

/// Ids are random: each is named by the order it first appears in.
fn name_ids(trace: Value) -> Value {
    fn is_id(s: &str) -> bool {
        sb_js::len16(s) == 36
            && s.char_indices().all(|(i, c)| match i {
                8 | 13 | 18 | 23 => c == '-',
                14 => c == '4',
                _ => c.is_ascii_hexdigit(),
            })
    }
    fn walk(v: Value, found: &mut Vec<String>) -> Value {
        match &v {
            Value::String(s) if is_id(&s.to_string_lossy()) => {
                let id = s.to_string_lossy();
                let at = found.iter().position(|f| *f == id).unwrap_or_else(|| {
                    found.push(id);
                    found.len() - 1
                });
                format!("id-{at}").into()
            }
            Value::Array(a) => Value::Array(a.iter().map(|v| walk(v.clone(), found)).collect()),
            // The script writes this trace through `JSON.stringify`, which has no -0.
            Value::Object(_)
                if v.get("$js")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.to_string_lossy() == "-0") =>
            {
                Value::Number(0.0)
            }
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| (k.clone(), walk(v.clone(), found)))
                    .collect(),
            ),
            _ => v.clone(),
        }
    }
    walk(trace, &mut Vec::new())
}

// ─── config store, tracker ───────────────────────────────────────────────────

fn store_case(input: &Value, trace: Rc<Trace>) -> Value {
    let mock = Rc::new(Mock::new(
        trace.clone(),
        strings(input, "config"),
        StorageCapabilities::ALL,
    ));
    let store = BudgetConfigStore::new(mock, env_of(strings(input, "env")));
    let config = |store: &BudgetConfigStore| config_value(&store.get_config().unwrap());
    let c = config(&store);
    trace.push(c);
    for update in list(input, "updates") {
        let done = attempt(
            store
                .update_config(&update_of(update))
                .map(|()| Value::Undefined),
        );
        // Both are read before either is pushed, as arguments of one call are.
        let c = config(&store);
        trace.push(done);
        trace.push(c);
    }
    trace.take()
}

struct Spend {
    trace: Rc<Trace>,
    entries: RefCell<Vec<(TrackerEntry, String)>>,
    state: RefCell<Option<String>>,
    next: RefCell<String>,
}

impl TrackerStorage for Spend {
    fn insert_budget_entry(&self, e: TrackerEntry) -> Result<(), AppError> {
        let v = obj(vec![
            ("costUsd", num(e.cost_usd)),
            ("model", opt_str(e.model.as_deref())),
            ("tokensIn", opt_num(e.tokens_in)),
            ("tokensOut", opt_num(e.tokens_out)),
            ("triggerName", opt_str(e.trigger_name.as_deref())),
            ("timestamp", self.trace.rel(e.timestamp)),
        ]);
        self.trace.call("insert", vec![v]);
        self.entries
            .borrow_mut()
            .push((e, self.next.borrow().clone()));
        Ok(())
    }

    fn sum_budget_since(&self, from: f64) -> Result<f64, AppError> {
        self.trace.call("since", vec![self.trace.rel(from)]);
        Ok(self
            .entries
            .borrow()
            .iter()
            .filter(|(e, _)| e.timestamp >= from)
            .fold(0.0, |s, (e, _)| s + e.cost_usd))
    }

    fn sum_budget_for_source(&self, source: &str, from: f64) -> Result<f64, AppError> {
        self.trace
            .call("forSource", vec![source.into(), self.trace.rel(from)]);
        Ok(self
            .entries
            .borrow()
            .iter()
            .filter(|(e, s)| e.timestamp >= from && s == source)
            .fold(0.0, |s, (e, _)| s + e.cost_usd))
    }

    fn set_daemon_state(&self, key: &str, value: &str) -> Result<(), AppError> {
        let at = sb_js::number::to_number(value);
        self.trace.call("set", vec![key.into(), self.trace.rel(at)]);
        *self.state.borrow_mut() = Some(value.to_owned());
        Ok(())
    }

    fn get_daemon_state(&self, key: &str) -> Result<Option<String>, AppError> {
        self.trace.call("get", vec![key.into()]);
        Ok(self.state.borrow().clone())
    }
}

async fn tracker_case(input: Value, trace: Rc<Trace>) -> Value {
    let t0 = sb_rt::date_now();
    trace.start.set(t0);
    // A stored instant is one of the recording's: moved to this run's clock.
    let stored = text(&input, "stored").map(|s| match s.parse::<f64>() {
        Ok(at) if at > 1e12 && at.is_finite() => format!("{}", t0 + (at - T0)),
        _ => s,
    });
    let spend = Rc::new(Spend {
        trace: trace.clone(),
        entries: RefCell::default(),
        state: RefCell::new(stored),
        next: RefCell::default(),
    });
    let config = input.get("config").unwrap();
    let tracker = BudgetTracker::new(
        spend.clone(),
        DaemonBudgetConfig {
            daily_budget_usd: float(config, "dailyBudgetUsd"),
            warn_pct: 0.8,
            limit_scope: text(config, "limitScope").map(|s| {
                if s == "daemon" {
                    DaemonBudgetScope::Daemon
                } else {
                    DaemonBudgetScope::System
                }
            }),
        },
    );
    for step in list(&input, "steps") {
        *spend.next.borrow_mut() = text(step, "source").unwrap();
        match text(step, "kind").unwrap().as_str() {
            "record" => {
                let options = get(step, "options").map(|o| CostOptions {
                    model: text(o, "model"),
                    tokens_in: float(o, "tokensIn"),
                    tokens_out: None,
                    trigger_name: text(o, "triggerName"),
                });
                tracker
                    .record_cost(float(step, "amount").unwrap(), options)
                    .unwrap();
            }
            "usage" => {
                let u = tracker.get_usage().unwrap();
                trace.push(obj(vec![
                    ("usedUsd", num(u.used_usd)),
                    ("limitUsd", opt_num(u.limit_usd)),
                    ("pct", num(u.pct)),
                    ("scope", u.scope.to_string().into()),
                ]));
            }
            "reset" => tracker.reset_budget().unwrap(),
            _ => advance(float(step, "advance").unwrap()).await,
        }
    }
    trace.take()
}

// ─── billing ─────────────────────────────────────────────────────────────────

fn tokens(v: &Value) -> TokenUsage {
    TokenUsage {
        input_tokens: float(v, "inputTokens").unwrap(),
        output_tokens: float(v, "outputTokens").unwrap(),
        total_tokens: float(v, "totalTokens").unwrap(),
        cache_creation_input_tokens: float(v, "cacheCreationInputTokens"),
        cache_read_input_tokens: float(v, "cacheReadInputTokens"),
        cache_read_field: None,
    }
}

fn tokens_value(u: &TokenUsage) -> Value {
    obj(vec![
        ("inputTokens", num(u.input_tokens)),
        ("outputTokens", num(u.output_tokens)),
        ("totalTokens", num(u.total_tokens)),
        (
            "cacheCreationInputTokens",
            opt_num(u.cache_creation_input_tokens),
        ),
        ("cacheReadInputTokens", opt_num(u.cache_read_input_tokens)),
    ])
}

const MEMBERS: [(&str, Option<&str>); 4] = [
    ("alpha", None),
    ("beta", Some("b-1")),
    ("beta", Some("")),
    ("gamma", Some("g-2")),
];

struct Provider {
    trace: Rc<Trace>,
    streaming: bool,
    reply: Result<ProviderResponse, AppError>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Provider {
    fn name(&self) -> String {
        "outer".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: self.streaming,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.trace.call("chat", Vec::new());
        self.reply.clone()
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Provider {
    async fn chat_stream(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: StreamCallback,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.trace.call("chatStream", Vec::new());
        self.reply.clone()
    }
}

struct Ledger {
    trace: Rc<Trace>,
    fails_at: u32,
    recorded: Cell<u32>,
}

impl ProviderUsageLedger for Ledger {
    fn record(&self, served: ServedUsage, billing: &ProviderCallBilling) -> Result<(), AppError> {
        self.recorded.set(self.recorded.get() + 1);
        let campaign = match billing {
            ProviderCallBilling::Ownerless(o) => opt_str(o.campaign_id.as_deref()),
            ProviderCallBilling::Run(_) => Value::Undefined,
        };
        self.trace.call(
            "record",
            vec![
                obj(vec![
                    ("provider", served.provider.into()),
                    ("model", opt_str(served.model.as_deref())),
                    ("usage", tokens_value(&served.usage)),
                ]),
                billing.purpose().into(),
                campaign,
            ],
        );
        if self.recorded.get() == self.fails_at {
            return Err(AppError::new("ledger failed"));
        }
        Ok(())
    }
}

async fn billing_case(input: Value, trace: Rc<Trace>) -> Value {
    let reply = input.get("reply").unwrap();
    let mut lost = LostUsage::new(Box::new(|i| {
        let (provider, model) = MEMBERS[i];
        (provider.to_owned(), model.map(str::to_owned))
    }));
    for part in list(&input, "lost") {
        lost.add(
            float(part, "member").unwrap() as usize,
            &tokens(part.get("usage").unwrap()),
        );
    }
    let response = if flag(&input, "throws") {
        let mut error = lost.on_error(AppError::new("upstream failed"));
        if flag(&input, "forget") {
            error = forget_billed_usage(error);
        }
        Err(error)
    } else {
        Ok(lost.on_response(ProviderResponse {
            text: "answer".into(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: get(reply, "usage").map(tokens),
            served_by: get(reply, "servedBy").map(|s| ProviderServedBy {
                provider: text(s, "provider").unwrap(),
                model: text(s, "model"),
            }),
            meta: None,
            auxiliary_usage: get(reply, "auxiliaryUsage").map(tokens),
        }))
    };
    let provider = Rc::new(Provider {
        trace: trace.clone(),
        streaming: flag(&input, "streaming"),
        reply: response,
    });
    let ledger = text(&input, "ledger").unwrap();
    install_provider_usage_ledger((ledger != "none").then(|| {
        Rc::new(Ledger {
            trace: trace.clone(),
            fails_at: match ledger.as_str() {
                "throwsFirst" => 1,
                "throwsSecond" => 2,
                _ => 0,
            },
            recorded: Cell::new(0),
        }) as Rc<dyn ProviderUsageLedger>
    }));
    let served = get(&input, "served").map(|s| AskedModel {
        provider: text(s, "provider").unwrap(),
        model: text(s, "model"),
    });
    let base = OwnerlessBilling {
        purpose: "planning".to_owned(),
        ownerless: BudgetSource::Chat,
        campaign_id: None,
        served: served.clone(),
    };
    let billing = match text(&input, "billing").unwrap().as_str() {
        "run" => ProviderCallBilling::Run(RunBilling {
            purpose: "verify".to_owned(),
            on_usage: None,
            served,
        }),
        "ownerless" => ProviderCallBilling::Ownerless(base),
        "noCampaign" => ProviderCallBilling::Ownerless(campaign_billing(base)),
        _ => ProviderCallBilling::Ownerless(for_campaign("camp-1", || {
            for_campaign("camp-2", || campaign_billing(base))
        })),
    };
    let run = if text(&input, "api").unwrap() == "chat" {
        billed_chat(provider, billing, "s".into(), Vec::new(), Vec::new(), None)
    } else {
        billed_stream_or_chat_text(provider, billing, "s".into(), "u".into(), None, None)
    };
    trace.call("called", Vec::new());
    let result = match run.await {
        Ok(r) => obj(vec![(
            "ok",
            obj(vec![(
                "auxiliaryUsage",
                r.auxiliary_usage
                    .as_ref()
                    .map_or(Value::Undefined, tokens_value),
            )]),
        )]),
        Err(e) => {
            let spend = e.spend.as_deref();
            obj(vec![
                ("err", e.message.as_str().into()),
                (
                    "usage",
                    spend
                        .and_then(|s| s.usage.as_ref())
                        .map_or(Value::Undefined, tokens_value),
                ),
                (
                    "usageBy",
                    spend.map_or(Value::Undefined, |s| {
                        Value::Array(
                            s.usage_by
                                .iter()
                                .map(|p| {
                                    obj(vec![
                                        ("provider", p.provider.as_str().into()),
                                        ("model", opt_str(p.model.as_deref())),
                                        ("usage", tokens_value(&p.usage)),
                                    ])
                                })
                                .collect(),
                        )
                    }),
                ),
            ])
        }
    };
    trace.logs();
    trace.push(result);
    install_provider_usage_ledger(None);
    trace.take()
}

fn served_case(input: &Value) -> Value {
    let reply = input.get("reply").unwrap();
    let usage = get(reply, "usage").map(tokens);
    let auxiliary = get(reply, "auxiliaryUsage").map(tokens);
    let served_by = get(reply, "servedBy").map(|s| ProviderServedBy {
        provider: text(s, "provider").unwrap(),
        model: text(s, "model"),
    });
    let error = input.get("error").unwrap();
    let mut thrown = AppError::new("x");
    thrown.spend = Some(Box::new(CarriedUsage {
        usage: get(error, "usage").map(tokens),
        usage_by: list(error, "usageBy")
            .iter()
            .map(|p| LostUsagePart {
                provider: text(p, "provider").unwrap(),
                model: text(p, "model"),
                usage: tokens(p.get("usage").unwrap()),
            })
            .collect(),
    }));
    let asked = get(input, "served").map(|s| AskedModel {
        provider: text(s, "provider").unwrap(),
        model: text(s, "model"),
    });
    let seen: Rc<RefCell<Vec<Value>>> = Rc::default();
    let into = seen.clone();
    let sink: ServedUsageSink = Rc::new(move |served: ServedUsage| {
        into.borrow_mut().push(obj(vec![
            ("provider", served.provider.into()),
            ("model", opt_str(served.model.as_deref())),
            ("usage", tokens_value(&served.usage)),
        ]));
        Ok(())
    });
    let unmeasured = report_served_usage(
        Some(&sink),
        ServedReply {
            usage: usage.as_ref(),
            served_by: served_by.as_ref(),
            auxiliary_usage: auxiliary.as_ref(),
        },
        "outer",
        asked.as_ref(),
    )
    .unwrap();
    let billed = report_failed_call_usage(Some(&sink), &thrown, "outer", asked.as_ref()).unwrap();
    obj(vec![
        (
            "unmeasured",
            unmeasured.map_or(Value::Null, |u| {
                obj(vec![
                    ("provider", u.provider.into()),
                    ("model", opt_str(u.model.as_deref())),
                    ("reason", u.reason.into()),
                ])
            }),
        ),
        ("billed", billed.into()),
        ("seen", Value::Array(seen.borrow().clone())),
    ])
}

fn run_case(case: &Case) -> Outcome {
    let trace = Rc::new(Trace::default());
    let (input, op) = (case.input.clone(), case.op.clone());
    Outcome::Ok(
        sb_rt::run(async move {
            sb_rt::use_virtual_time();
            trace.skip_logs();
            match op.as_str() {
                "manager" => manager_case(input, trace).await,
                "store" => store_case(&input, trace),
                "tracker" => tracker_case(input, trace).await,
                "billing" => billing_case(input, trace).await,
                "served" => served_case(&input),
                _ => {
                    let used = float(&input, "used").unwrap();
                    let limit = float(&input, "limit").unwrap();
                    let a = get(&input, "a").map(tokens);
                    let b = tokens(input.get("b").unwrap());
                    obj(vec![
                        ("usage", usage_value(&to_budget_usage(used, limit))),
                        ("merged", tokens_value(&merge_token_usage(a.as_ref(), &b))),
                    ])
                }
            }
        })
        .unwrap(),
    )
}

#[test]
fn replays_the_recorded_cases() {
    let dir = sb_replay::TempDir::new().unwrap();
    sb_log::logger::create_logger("debug", &dir.join("replay.log")).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-budget");
    for name in ["cases.json", "heldout.json"] {
        let path = fixtures.join(name);
        if name == "cases.json" || sb_replay::exists(&path) {
            let report = assert_replay(&path, run_case);
            eprintln!("{name}: {report}");
        }
    }
}
