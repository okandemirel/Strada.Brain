//! Replays `rust/fixtures/sb-daemon/W9-DMN4`: the worlds of `worlds.ts` run here as
//! `deploy.ts` runs them on the original, with real processes. Compared: what each step
//! returned, every spawn with its whole environment, the log lines and the events. Windows starts
//! none of the worlds' `sh` scripts; its answers are recorded there (`<name>.windows.json`).
#![allow(clippy::unwrap_used)]

mod common;
mod deploy_common;
mod deploy_edges;

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;
use std::rc::{Rc, Weak};

use common::world::{Ledger, Tasks, Trace, event};
use deploy_common::masks::{mask_ids, mask_summary_time};
use deploy_common::{Logs, Turns, logs};
use deploy_edges::EDGES;
use sb_budget::daemon::budget::budget_tracker::BudgetTracker;
use sb_contracts::config::subsystem_config_types::{
    DaemonBackoffConfig, DaemonBudgetConfig, DaemonConfig, DaemonHeartbeatConfig,
    DaemonSecurityConfig, DaemonTriggersConfig, DeploymentConfig, DeploymentUrgency,
};
use sb_contracts::core::event_bus::typed_event_bus;
use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::daemon::daemon_types::{CircuitState, ITrigger};
use sb_daemon::daemon::deployment::deployment_executor::{
    DeploymentExecutor, DeploymentExecutorOptions, Proposal,
};
use sb_daemon::daemon::deployment::deployment_types::{
    DeployError, DeployResult, DeploymentStats, ReadinessResult,
};
use sb_daemon::daemon::deployment::readiness_checker::ReadinessChecker;
use sb_daemon::daemon::deployment::validate_script_path::validate_script_path;
use sb_daemon::daemon::heartbeat_loop::{HeartbeatLoop, HeartbeatParts};
use sb_daemon::daemon::propose_deployment::{DeployProposalOutcome, propose_deployment};
use sb_daemon::daemon::resilience::circuit_breaker::CircuitBreaker;
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::security::daemon_security_policy::DaemonSecurityPolicy;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::deploy_approval_bridge::register_deploy_approval_bridge;
use sb_daemon::daemon::triggers::deploy_trigger::DeployTrigger;
use sb_js::JsString;
use sb_js::json::{Object, Value, parse, stringify};
use sb_log::MetaValue;
use sb_log::runtime_paths::Env;
use sb_proc::host::{Child, ChildEvent, Host, Listener, ProcError, SpawnSpec, Stdio, SystemHost};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_replay::{Case, Outcome, TempDir, assert_replay, object};
use sb_rt::{Bus, BusListener, Emit, Handled, date_now, start};

const TIMES: [&str; 9] = [
    "proposedAt",
    "approvedAt",
    "duration",
    "durationMs",
    "timestamp",
    "readinessTimestamp",
    "createdAt",
    "expiresAt",
    "decidedAt",
];

fn text(value: impl AsRef<str>) -> Value {
    Value::String(value.as_ref().into())
}

fn member<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key)
}

fn string(value: &Value) -> String {
    value
        .as_str()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

fn number_of(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => Some(*n),
        _ => None,
    }
}

/// Times differ on every run; `undefined` members are not there in JSON.
fn blank(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(blank).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(_, v)| **v != Value::Undefined)
                .map(|(k, v)| {
                    let key = k.to_string_lossy();
                    let timed = (TIMES.contains(&key.as_str()) || key == "expiredAt")
                        && number_of(v).is_some_and(|n| n != 0.0 || key.starts_with("duration"));
                    let v = if timed { text("<time>") } else { blank(v) };
                    (k.clone(), v)
                })
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

/// The real host, keeping what reaches `spawn`.
struct Recording {
    system: SystemHost,
    spawns: Rc<RefCell<Vec<Value>>>,
    turns: Rc<Turns>,
}

impl Host for Recording {
    fn platform(&self) -> String {
        self.system.platform()
    }
    fn env(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn exec_path(&self) -> String {
        self.system.exec_path()
    }
    fn exists(&self, path: &str) -> bool {
        self.system.exists(path)
    }
    fn now(&self) -> f64 {
        self.system.now()
    }
    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        let mut env = spec.env.clone().unwrap();
        env.sort();
        let env: Object = env
            .into_iter()
            .map(|(k, v)| (JsString::from(k.as_str()), text(v)))
            .collect();
        let stdio = match spec.stdio {
            Stdio::Output => Value::Array(vec![text("ignore"), text("pipe"), text("pipe")]),
            Stdio::Ignore => text("ignore"),
            Stdio::All => text("pipe"),
        };
        let seen = object([
            ("file", text(&spec.file)),
            ("args", Value::Array(spec.args.iter().map(text).collect())),
            ("cwd", text(spec.cwd.as_deref().unwrap_or(""))),
            ("env", Value::Object(env)),
            ("detached", Value::Bool(spec.detached)),
            ("windowsHide", Value::Bool(spec.windows_hide)),
            ("stdio", stdio),
        ]);
        let turns = Rc::clone(&self.turns);
        let child = self.system.spawn(
            spec,
            Rc::new(move |event| {
                if let ChildEvent::Close(status) = &event
                    && status.code.is_none_or(|code| code >= 0)
                {
                    turns.restart();
                }
                listener(event);
            }),
        )?;
        // One the system refuses outright is not a spawn.
        self.spawns.borrow_mut().push(seen);
        Ok(child)
    }
    fn kill(&self, pid: f64, signal: &str) -> bool {
        self.system.kill(pid, signal)
    }
}

fn result_value(result: &DeployResult) -> Value {
    object([
        ("success", result.success.into()),
        (
            "exitCode",
            result
                .exit_code
                .map_or(Value::Null, |c| Value::Number(c as f64)),
        ),
        ("signal", result.signal.as_ref().map_or(Value::Null, text)),
        ("stdout", Value::String(result.stdout.clone())),
        ("stderr", Value::String(result.stderr.clone())),
        ("durationMs", Value::Number(result.duration_ms)),
    ])
}

fn readiness_value(result: &ReadinessResult) -> Value {
    object([
        ("ready", result.ready.into()),
        (
            "reason",
            result.reason.as_ref().map_or(Value::Undefined, text),
        ),
        ("testPassed", result.test_passed.into()),
        ("gitClean", result.git_clean.into()),
        ("branchMatch", result.branch_match.into()),
        ("timestamp", Value::Number(result.timestamp)),
        ("cached", result.cached.into()),
    ])
}

fn stats_value(stats: &DeploymentStats) -> Value {
    object([
        ("totalDeployments", Value::Number(stats.total_deployments)),
        ("successful", Value::Number(stats.successful)),
        ("failed", Value::Number(stats.failed)),
        (
            "lastDeployment",
            stats
                .last_deployment
                .as_ref()
                .map_or(Value::Undefined, |e| e.to_value()),
        ),
        (
            "circuitBreakerState",
            text(stats.circuit_breaker_state.as_str()),
        ),
    ])
}

/// What a step's call returned or threw.
type Attempt = Vec<(&'static str, Value)>;

fn ok(value: Value) -> Attempt {
    vec![("ok", value)]
}

fn done() -> Attempt {
    Vec::new()
}

fn thrown(name: &str, message: &str) -> Attempt {
    vec![(
        "err",
        object([("name", text(name)), ("message", text(message))]),
    )]
}

fn attempt<T>(result: Result<T, DeployError>, value: impl FnOnce(T) -> Attempt) -> Attempt {
    match result {
        Ok(found) => value(found),
        Err(error) => thrown(&error.name, &error.message),
    }
}

fn as_object(entries: Attempt) -> Value {
    Value::Object(
        entries
            .into_iter()
            .map(|(k, v)| (JsString::from(k), v))
            .collect::<Object>(),
    )
}

struct Events(Bus<DaemonEvent>);

impl Emit<DaemonEvent> for Events {
    fn emit(&self, event: &DaemonEvent) {
        self.0.emit(event);
    }
}

struct Deployment {
    executor: DeploymentExecutor,
    trigger: DeployTrigger,
    heartbeat: HeartbeatLoop,
}

struct World {
    root: String,
    project_root: String,
    config: DeploymentConfig,
    env: Rc<Env>,
    host: Rc<Recording>,
    spawns: Rc<RefCell<Vec<Value>>>,
    logs: Rc<Logs>,
    events: Rc<RefCell<Vec<Value>>>,
    bus: Rc<Bus<DaemonEvent>>,
    emitter: Rc<Events>,
    storage: Rc<DaemonStorage>,
    queue: Rc<ApprovalQueue>,
    breaker: Rc<CircuitBreaker>,
    checker: ReadinessChecker,
    registered: bool,
    deployment: RefCell<Option<Rc<Deployment>>>,
    ids: RefCell<Vec<String>>,
    /// One of the worlds of `edges.ts`, whose turns are counted.
    edges: bool,
    me: Weak<World>,
    _listeners: Vec<BusListener<DaemonEvent>>,
}

fn configuration(input: &Value, base: &Value) -> DeploymentConfig {
    let get = |key: &str| {
        member(input, "config")
            .and_then(|c| member(c, key))
            .or_else(|| member(base, key))
            .cloned()
            .unwrap_or(Value::Null)
    };
    // `{ scriptPath: undefined }` is written as `$js`.
    let optional = |key: &str| get(key).as_str().map(|s| s.to_string_lossy());
    let num = |key: &str| number_of(&get(key)).unwrap();
    DeploymentConfig {
        enabled: true,
        script_path: optional("scriptPath"),
        test_command: string(&get("testCommand")),
        target_branch: string(&get("targetBranch")),
        require_clean_git: get("requireCleanGit") == Value::Bool(true),
        test_timeout_ms: num("testTimeoutMs"),
        execution_timeout_ms: num("executionTimeoutMs"),
        cooldown_minutes: num("cooldownMinutes"),
        notification_urgency: match string(&get("notificationUrgency")).as_str() {
            "low" => DeploymentUrgency::Low,
            "medium" => DeploymentUrgency::Medium,
            "high" => DeploymentUrgency::High,
            _ => DeploymentUrgency::Critical,
        },
        post_script_path: optional("postScriptPath"),
        rollback_script_path: optional("rollbackScriptPath"),
    }
}

fn daemon_config() -> DaemonConfig {
    DaemonConfig {
        heartbeat: DaemonHeartbeatConfig {
            interval_ms: 2_000_000_000.0,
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
            base_cooldown_ms: 300_000.0,
            max_cooldown_ms: 3_600_000.0,
            failure_threshold: 2.0,
        },
        timezone: String::new(),
        triggers: DaemonTriggersConfig {
            webhook_secret: None,
            webhook_rate_limit: "10/min".to_owned(),
            dedup_window_ms: 0.0,
            default_debounce_ms: 0.0,
            checklist_morning_hour: 9.0,
            checklist_afternoon_hour: 14.0,
            checklist_evening_hour: 18.0,
        },
        trigger_fire_retention_days: 30.0,
    }
}

/// A promise a timer resolves: whoever awaits it goes on in a microtask, not in the timer's call.
async fn sleep(ms: f64) {
    sb_rt::sleep(ms).await;
    sb_rt::yield_now().await;
}

async fn until(state: impl Fn() -> bool) {
    for _ in 0..3000 {
        if state() {
            return;
        }
        sleep(20.0).await;
    }
    panic!("the state never came");
}

impl World {
    fn place(&self, template: &str) -> String {
        template.replace("$ROOT", &self.root)
    }

    fn open(&self) -> Result<DeploymentExecutor, DeployError> {
        let breaker = Rc::clone(&self.breaker);
        DeploymentExecutor::new(
            self.config.clone(),
            &self.project_root,
            self.logs.clone(),
            self.storage.db().clone(),
            self.storage.get_database().unwrap(),
            DeploymentExecutorOptions {
                circuit_state: Some(Box::new(move || breaker.get_state())),
            },
            self.host.clone(),
            Rc::clone(&self.env),
        )
    }

    fn deployment(&self) -> Result<Rc<Deployment>, DeployError> {
        if let Some(deployment) = self.deployment.borrow().as_ref() {
            return Ok(Rc::clone(deployment));
        }
        let executor = self.open()?;
        let trigger = DeployTrigger::new(
            Rc::new(self.checker.clone()),
            self.queue.clone(),
            self.breaker.clone(),
            Rc::new(executor.clone()),
            self.config.clone(),
            self.logs.clone(),
        );
        let registry = Rc::new(TriggerRegistry::new());
        if self.registered {
            registry.register(Rc::new(trigger.clone())).unwrap();
        }
        // The loop never takes the listener off again in a world.
        let _ = register_deploy_approval_bridge(
            self.bus.clone(),
            self.queue.clone(),
            Rc::new(trigger.clone()),
            self.logs.clone(),
        );
        let config = daemon_config();
        let policy = Rc::new(DaemonSecurityPolicy::new(
            Box::new(|_| Some(false)),
            Rc::clone(&self.queue),
            HashSet::new(),
            false,
        ));
        let heartbeat = HeartbeatLoop::new(HeartbeatParts {
            registry,
            task_manager: Rc::new(Tasks::new(Rc::new(Trace::default()))),
            budget_tracker: Rc::new(BudgetTracker::new(
                Rc::new(Ledger(Rc::clone(&self.storage))),
                config.budget.clone(),
            )),
            security_policy: policy,
            approval_queue: Rc::clone(&self.queue),
            storage: Rc::clone(&self.storage),
            identity_manager: None,
            event_bus: self.emitter.clone(),
            config,
            deduplicator: None,
            provider_health: ProviderHealthRegistry::new(
                PartialHealthConfig::default(),
                Env::default(),
            ),
        });
        let deployment = Rc::new(Deployment {
            executor,
            trigger,
            heartbeat,
        });
        *self.deployment.borrow_mut() = Some(Rc::clone(&deployment));
        Ok(deployment)
    }

    fn id(&self, reference: &Value) -> String {
        match number_of(reference) {
            Some(n) => self.ids.borrow()[n as usize].clone(),
            None => string(reference),
        }
    }

    fn pending_id(&self) -> String {
        self.queue.get_pending().unwrap()[0].id.clone()
    }

    fn pending_proposal(&self) -> Option<String> {
        let pending = self.queue.get_pending().unwrap();
        pending
            .first()
            .and_then(|entry| entry.params.get("proposalId"))
            .map(string)
    }

    /// Nothing is being deployed any more.
    async fn settled(&self) {
        let deployment = self.deployment().unwrap();
        until(|| !deployment.executor.is_in_progress()).await;
        sleep(100.0).await;
    }

    fn sql(&self, sql: String) -> Attempt {
        let connection = self.storage.get_database().unwrap();
        let ran = self
            .storage
            .db()
            .with(&connection, move |c| sb_sqlite::exec(c, &sql));
        attempt(ran.map_err(DeployError::from), |()| done())
    }

    async fn step(&self, step: &[Value]) -> Attempt {
        let op = string(&step[0]);
        let arg = |i: usize| step.get(i).cloned().unwrap_or(Value::Null);
        let said = |i: usize| arg(i).as_str().map(|s| s.to_string_lossy());
        match op.as_str() {
            "check" => {
                let force = arg(1) == Value::Bool(true);
                self.timed(self.checker.check_readiness(force), |r| {
                    ok(readiness_value(&r))
                })
                .await
            }
            "invalidate" => {
                self.checker.invalidate_cache();
                done()
            }
            "validate" => attempt(
                validate_script_path(&self.place(&said(1).unwrap()), &self.project_root),
                |path| ok(text(path)),
            ),
            _ => match self.deployment() {
                Ok(d) => self.deployment_step(&d, step).await,
                Err(error) => thrown(&error.name, &error.message),
            },
        }
    }

    async fn deployment_step(&self, d: &Deployment, step: &[Value]) -> Attempt {
        let op = string(&step[0]);
        let arg = |i: usize| step.get(i).cloned().unwrap_or(Value::Null);
        let said = |i: usize| arg(i).as_str().map(|s| s.to_string_lossy());
        let execute = |approved_by: Option<String>| {
            d.executor.execute(Proposal {
                id: self.id(&arg(1)),
                approved_by,
                agent_id: None,
            })
        };
        match op.as_str() {
            "propose" => {
                sleep(5.0).await;
                attempt(d.executor.log_proposal(said(1).as_deref()), |id| {
                    self.ids.borrow_mut().push(id.clone());
                    ok(text(id))
                })
            }
            "execute" => self.timed(execute(said(2)), |r| ok(result_value(&r))).await,
            "history" => attempt(
                d.executor.get_history(deploy_edges::limit(&arg(1))),
                |rows| ok(Value::Array(rows.iter().map(|r| r.to_value()).collect())),
            ),
            "stats" => {
                let state = said(1).map(|s| match s.as_str() {
                    "OPEN" => CircuitState::Open,
                    "HALF_OPEN" => CircuitState::HalfOpen,
                    _ => CircuitState::Closed,
                });
                attempt(d.executor.get_stats(state), |s| ok(stats_value(&s)))
            }
            "inProgress" => ok(d.executor.is_in_progress().into()),
            "cancel" => attempt(d.executor.cancel(), |()| done()),
            "cancelDuring" => {
                let running = start(execute(None));
                let marker = format!("{}/{}", self.root, said(2).unwrap());
                // A deploy that ended wrote none: Windows starts no `sh` script.
                until(|| Path::new(&marker).exists() || running.is_settled()).await;
                let cancelled = attempt(d.executor.cancel(), |()| done());
                let result = attempt(running.await, |r| ok(result_value(&r)));
                vec![
                    ("cancelled", as_object(cancelled)),
                    ("result", as_object(result)),
                ]
            }
            "while" => {
                let running = start(execute(None));
                let marker = format!("{}/{}", self.root, said(2).unwrap());
                until(|| Path::new(&marker).exists() || running.is_settled()).await;
                let mut inner = Vec::new();
                for step in arg(4).as_array().unwrap() {
                    let step = step.as_array().unwrap();
                    let found = Box::pin(self.step(step)).await;
                    inner.push(as_object(found));
                }
                std::fs::write(format!("{}/{}", self.root, said(3).unwrap()), "").unwrap();
                let result = attempt(running.await, |r| ok(result_value(&r)));
                vec![
                    ("inner", Value::Array(inner)),
                    ("result", as_object(result)),
                ]
            }
            "interrupt" => self.sql(format!(
                "UPDATE deployment_log SET status = 'executing' WHERE id = '{}'",
                self.id(&arg(1))
            )),
            "reopen" => attempt(self.open(), |_| done()),
            "ready" => {
                self.timed(d.trigger.trigger_readiness_check(), |r| {
                    ok(readiness_value(&r))
                })
                .await
            }
            "shouldFire" => {
                let offset = number_of(&arg(1)).unwrap_or(0.0);
                match d.trigger.should_fire(date_now() + offset) {
                    Ok(fires) => ok(fires.into()),
                    Err(error) => thrown(&error.name, &error.message),
                }
            }
            "fire" => {
                sleep(5.0).await;
                match d.trigger.on_fired(date_now()) {
                    Ok(()) => {
                        self.ids.borrow_mut().extend(self.pending_proposal());
                        done()
                    }
                    Err(error) => thrown(&error.name, &error.message),
                }
            }
            "state" => ok(text(d.trigger.get_state().as_str())),
            // With nothing pending the original's `pending()!.id` throws.
            "approve" if self.queue.get_pending().unwrap().is_empty() => thrown(
                "TypeError",
                "Cannot read properties of undefined (reading 'id')",
            ),
            "approve" => {
                self.queue
                    .approve(&self.pending_id(), said(1).as_deref())
                    .unwrap();
                sleep(50.0).await;
                self.settled().await;
                done()
            }
            // With nothing pending the original's `pending()!.id` throws.
            "deny" if self.queue.get_pending().unwrap().is_empty() => thrown(
                "TypeError",
                "Cannot read properties of undefined (reading 'id')",
            ),
            "deny" => {
                self.queue
                    .deny(&self.pending_id(), said(1).as_deref())
                    .unwrap();
                sleep(50.0).await;
                done()
            }
            "expire" => {
                let ran = self.sql("UPDATE approval_queue SET expires_at = 1".to_owned());
                self.queue.expire_stale().unwrap();
                ran
            }
            "enqueue" => {
                let params = arg(3).as_object().cloned().unwrap_or_default();
                self.queue
                    .enqueue(&said(1).unwrap(), &params, said(2).as_deref(), None)
                    .unwrap();
                done()
            }
            "audit" => {
                let rows = self.queue.get_audit_log(None).unwrap();
                ok(Value::Array(
                    rows.into_iter()
                        .map(|row| {
                            object([
                                ("toolName", text(&row.tool_name)),
                                (
                                    "paramsSummary",
                                    row.params_summary.map_or(Value::Undefined, Value::String),
                                ),
                                ("decision", text(&row.decision)),
                                ("decidedBy", row.decided_by.map_or(Value::Undefined, text)),
                                (
                                    "triggerName",
                                    row.trigger_name.map_or(Value::Undefined, text),
                                ),
                                ("timestamp", Value::Number(row.timestamp)),
                            ])
                        })
                        .collect(),
                ))
            }
            "start" => {
                d.heartbeat.start().unwrap();
                done()
            }
            // The registry of this world never had it.
            "unregistered" => done(),
            "proposeNow" => {
                let readiness = match self.checker.check_readiness(true).await {
                    Ok(readiness) => readiness,
                    Err(error) => return thrown(&error.name, &error.message),
                };
                sleep(5.0).await;
                let outcome =
                    propose_deployment(&d.heartbeat, Some(&d.trigger), readiness).unwrap();
                if let Some(made) = self.pending_proposal()
                    && !self.ids.borrow().contains(&made)
                {
                    self.ids.borrow_mut().push(made);
                }
                ok(outcome_value(outcome))
            }
            "proposeWithout" => attempt(self.checker.check_readiness(false).await, |readiness| {
                let outcome = propose_deployment(&d.heartbeat, None, readiness);
                ok(outcome_value(outcome.unwrap()))
            }),
            _ => self.edge_step(step).await,
        }
    }

    /// One entry of the trace: the step, what it returned and what it did.
    fn entry(&self, op: &str, found: Attempt) -> Value {
        let mut entries: Object = [(JsString::from("op"), text(op))].into_iter().collect();
        for (key, value) in found {
            entries.insert(key, value);
        }
        let (spawns, lines, events) = self.take_trace();
        entries.insert("spawns", spawns);
        entries.insert("logs", lines);
        entries.insert("events", events);
        Value::Object(entries)
    }

    fn take_trace(&self) -> (Value, Value, Value) {
        let spawns = self.spawns.borrow_mut().split_off(0);
        let lines = self.logs.lines.borrow_mut().split_off(0);
        let heard = self.logs.heard.borrow_mut().split_off(0);
        let lines = lines
            .into_iter()
            .zip(heard)
            .map(|((level, message, meta), turn)| {
                let meta = meta.map(|meta| {
                    let entries = meta.iter().filter_map(|(key, value)| match value {
                        MetaValue::Data(value) => Some((key.clone(), value.clone())),
                        _ => None,
                    });
                    Value::Object(entries.collect::<Object>())
                });
                object([
                    ("level", text(level)),
                    ("message", Value::String(message)),
                    ("meta", meta.unwrap_or(Value::Undefined)),
                    ("tick", if self.edges { turn } else { Value::Undefined }),
                ])
            })
            .collect();
        let events = self.events.borrow_mut().split_off(0);
        (
            Value::Array(spawns),
            Value::Array(lines),
            Value::Array(events),
        )
    }
}

fn outcome_value(outcome: DeployProposalOutcome) -> Value {
    match outcome {
        DeployProposalOutcome::Proposed => object([("proposed", true.into())]),
        DeployProposalOutcome::NotProposed { reason } => {
            object([("proposed", false.into()), ("reason", text(reason))])
        }
    }
}

/// What the bus and the process reported.
type Reported = Rc<RefCell<Vec<Value>>>;

fn build(
    input: &Value,
    base_config: &Value,
    base_env: &Value,
    dir: &TempDir,
    events: Reported,
    edges: bool,
) -> Rc<World> {
    let root = sb_js::path::join(&[&dir.path(), "project"]);
    std::fs::create_dir_all(format!("{root}/home")).unwrap();
    let place = |s: &str| s.replace("$ROOT", &root);
    let at = |relative: &str| sb_js::path::resolve(&[&root, relative], String::new);
    for file in member(input, "files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let path = at(&string(member(file, "path").unwrap()));
        std::fs::create_dir_all(sb_js::path::dirname(&path)).unwrap();
        std::fs::write(&path, string(member(file, "body").unwrap())).unwrap();
        let mode = member(file, "mode")
            .and_then(number_of)
            .unwrap_or(f64::from(0o644));
        sb_log::node_fs::set_mode(&path, mode as u32).unwrap();
    }
    for link in member(input, "links")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let target = place(&string(member(link, "target").unwrap()));
        sb_log::node_fs::symlink(&target, &at(&string(member(link, "path").unwrap()))).unwrap();
    }

    let env = member(input, "env")
        .unwrap_or(base_env)
        .as_object()
        .unwrap();
    let env: Rc<Env> = Rc::new(
        env.iter()
            .map(|(k, v)| (k.to_string_lossy(), place(&string(v))))
            .collect(),
    );
    let config = configuration(input, base_config);
    let project_root = member(input, "root").map_or_else(|| root.clone(), |r| place(&string(r)));
    let spawns: Rc<RefCell<Vec<Value>>> = Rc::default();
    let log = logs();
    *log.refuses.borrow_mut() = deploy_edges::refuses(input);
    let host = Rc::new(Recording {
        system: SystemHost::default(),
        spawns: Rc::clone(&spawns),
        turns: Rc::clone(&log.turns),
    });

    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = Rc::new(DaemonStorage::new(db, dir.join("daemon.db")));
    storage.initialize().unwrap();
    let bus = Rc::new(typed_event_bus::<DaemonEvent>());
    let mut listeners: Vec<BusListener<DaemonEvent>> = [
        "daemon:approval_requested",
        "daemon:approval_decided",
        "daemon:trigger_fired",
        "daemon:trigger_failed",
        "daemon:trigger_deduplicated",
    ]
    .into_iter()
    .map(|name| {
        let seen = Rc::clone(&events);
        let listener: BusListener<DaemonEvent> = Rc::new(move |emitted| {
            let mut entry: Object = [(JsString::from("event"), text(name))]
                .into_iter()
                .collect();
            let recorded = event(emitted);
            for (key, value) in recorded.get("payload").unwrap().as_object().unwrap().iter() {
                entry.insert(key.clone(), value.clone());
            }
            seen.borrow_mut().push(Value::Object(entry));
            Handled::Done(Ok(()))
        });
        bus.on(name, &listener);
        listener
    })
    .collect();
    let emitter = Rc::new(Events((*bus).clone()));
    let queue = Rc::new(ApprovalQueue::new(
        Rc::clone(&storage),
        30.0,
        Some(emitter.clone()),
    ));
    if member(input, "eager").is_some() {
        listeners.push(deploy_edges::approve_at_once(&bus, &queue));
    }
    let breaker = Rc::new(CircuitBreaker::new(2.0, 3_600_000.0, 3_600_000.0));
    let checker = ReadinessChecker::new(
        config.clone(),
        &project_root,
        log.clone(),
        host.clone(),
        Rc::clone(&env),
    );
    let registered = !member(input, "steps")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .any(|step| {
            step.as_array()
                .is_some_and(|s| string(&s[0]) == "unregistered")
        });
    Rc::new_cyclic(|me| World {
        root,
        project_root,
        config,
        env,
        host,
        spawns,
        logs: log,
        events,
        bus,
        emitter,
        storage,
        queue,
        breaker,
        checker,
        registered,
        deployment: RefCell::new(None),
        ids: RefCell::default(),
        edges,
        me: Weak::clone(me),
        _listeners: listeners,
    })
}

async fn play(input: Value, events: Reported, edges: bool) -> Value {
    let (base_config, base_env) = bases();
    let dir = TempDir::new().unwrap();
    let world = build(&input, &base_config, &base_env, &dir, events, edges);
    let mut steps = Vec::new();
    for step in member(&input, "steps").and_then(Value::as_array).unwrap() {
        world.take_trace();
        world.logs.turns.stop();
        // As after an `await` there.
        sb_rt::yield_now().await;
        let step = step.as_array().unwrap();
        let found = world.step(step).await;
        if edges {
            for _ in 0..20 {
                sb_rt::yield_now().await;
            }
        }
        steps.push(world.entry(&string(&step[0]), found));
    }
    let deployment = world.deployment.borrow().clone();
    if let Some(deployment) = deployment {
        if edges {
            world.settled().await;
            steps.push(world.entry("end", done()));
        }
        let stopped = deployment.heartbeat.clone().shutdown().await;
        // Some edge worlds end without a database.
        assert!(edges || stopped.is_ok());
    }
    let trace = stringify(&blank(&Value::Array(steps))).unwrap();
    let trace = mask_folders(
        mask_summary_time(&trace.to_string()),
        &world.root,
        &dir.path(),
    );
    parse(&mask_ids(&trace)).unwrap()
}

/// The world's folders as `$ROOT` and `$BASE` in the trace's JSON text, where a `\` of Windows is
/// written twice, or four times in JSON held by a string; there also the drive of `path.resolve("/")`.
fn mask_folders(mut trace: String, root: &str, base: &str) -> String {
    for (folder, name) in [(root, "$ROOT"), (base, "$BASE")] {
        let once = folder.replace('\\', "\\\\");
        let twice = once.replace('\\', "\\\\");
        for spelled in [twice.as_str(), once.as_str(), folder] {
            trace = trace.replace(spelled, name);
        }
    }
    if cfg!(windows) {
        let cwd = std::env::current_dir().unwrap();
        let drive: String = cwd.to_string_lossy().chars().take(2).collect();
        trace = trace.replace(&format!("{drive}\\"), "$DRIVE\\");
    }
    trace
}

/// `BASE_CONFIG` and `BASE_ENV` of `worlds.ts`.
fn bases() -> (Value, Value) {
    let value = |json: &str| parse(json).unwrap();
    (
        value(
            r#"{"scriptPath":"scripts/deploy.sh","testCommand":"./bin/check","targetBranch":"main",
            "requireCleanGit":true,"testTimeoutMs":600000,"executionTimeoutMs":600000,
            "cooldownMinutes":30,"notificationUrgency":"high"}"#,
        ),
        value(
            r#"{"PATH":"$ROOT/bin:/usr/bin:/bin","HOME":"$ROOT/home","SHELL":"/bin/invented-shell",
            "LANG":"tr_TR.UTF-8","TERM":"dumb","NODE_ENV":"staging",
            "UNRELATED_SETTING":"never for a deploy script"}"#,
        ),
    )
}

fn replay(file: &str) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-daemon/W9-DMN4")
        .join(file);
    assert_replay(&fixture, |case: &Case| {
        let input = case.input.clone();
        let got = Rc::new(RefCell::new(Value::Null));
        let out = Rc::clone(&got);
        let events: Reported = Rc::default();
        let edges = file == EDGES;
        sb_rt::run_with(deploy_edges::hooks(&events), async move {
            *out.borrow_mut() = play(input, events, edges).await;
        })
        .unwrap();
        Outcome::Ok(got.borrow().clone())
    });
}

#[test]
fn the_deployment_behaves_as_the_original_did_in_every_recorded_world() {
    replay("deploy.json");
}

#[test]
fn scripts_the_system_itself_refuses_or_reads() {
    replay("system.json");
}

#[test]
fn what_throws_fails_or_meets_does_so_as_in_the_original() {
    replay(EDGES);
}
