//! The Rust twin of `play` in `W8-TSK2/record-world.ts`.

#[path = "../../../sb-budget/tests/common/daemon_storage.rs"]
#[allow(dead_code)]
mod daemon_storage;
pub mod fakes;
mod inputs;
mod payloads;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_agent::agents::liveness_hub::notify_task_liveness;
use sb_budget::budget::owner::BudgetProcessOptions;
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_budget::daemon::budget::budget_tracker::BudgetTracker;
use sb_contracts::AppError;
use sb_contracts::config::subsystem_config_types::DaemonBudgetConfig;
use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_contracts::tasks::orchestrator_contract::{
    IBackgroundExecutor, IOrchestrator, ProgressSink,
};
use sb_contracts::tasks::types::{
    TaskCancelReason, TaskProgressKind, TaskProgressSignal, TaskProgressUpdate, TaskStatus,
};
use sb_goals::goals::decompose::decomposer::{DecomposerSettings, GoalDecomposer};
use sb_goals::goals::goal_storage::GoalStorage;
use sb_goals::tasks::checkpoint_replay::{ReplayStart, replay_by_hand};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry, SuccessKind,
};
use sb_records::tasks::task_storage::TaskStorage;
use sb_replay::TempDir;
use sb_rt::common::project_write_lock::{
    LockOptions, ProjectWriteLockHandle, acquire_project_write_lock,
};
use sb_rt::{AbortController, AbortReason};
use sb_sqlite::Db;
use sb_tasks::tasks::background_executor::LeaseSource;
use sb_tasks::tasks::background_executor::{BackgroundExecutor, BackgroundExecutorOptions};
use sb_tasks::tasks::task_manager::{TaskEvent, TaskManager};
use sb_verify::agents::autonomy::run_design_doc::RunDesignDoc;
use sb_workspace::agents::multi::workspace_lease_manager::WorkspaceLeaseRequest;

use crate::common::{arr, flag, num, opt, text};
use daemon_storage::DaemonStorage;
use fakes::{Admitter, Leases, Monitor, Runners, Scene, Scripts, Wallet};
use inputs::{Faulty, Host, ProjectDir, Scoped, change_repo, envelope, options};
use payloads::{daemon_payload, object, some, workspace_payload};

pub type Trace = Rc<RefCell<Vec<Value>>>;

pub fn push(trace: &Trace, entry: Vec<Value>) {
    trace.borrow_mut().push(entry.into());
}

pub fn sort_keys(value: &Value) -> Value {
    match value {
        Value::Array(items) => items.iter().map(sort_keys).collect::<Vec<_>>().into(),
        Value::Object(object) => {
            let mut entries: Vec<(JsString, Value)> = object
                .iter()
                .map(|(k, v)| (k.clone(), sort_keys(v)))
                .collect();
            entries.sort_by(|a, b| a.0.units().cmp(b.0.units()));
            Value::Object(entries.into_iter().collect())
        }
        other => other.clone(),
    }
}

pub fn clean(value: &Value) -> Value {
    sort_keys(value)
}

pub fn num_of(value: &Value, key: &str) -> f64 {
    num(value, key)
}

pub fn strings_of(value: &Value, key: &str) -> Vec<String> {
    arr(value, key)
        .iter()
        .filter_map(Value::as_str)
        .map(ToString::to_string)
        .collect()
}

pub fn git(root: &str, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(["-c", "user.email=a@example.invalid", "-c", "user.name=a"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

pub fn progress_update(value: &Value) -> TaskProgressUpdate {
    if let Some(line) = value.as_str() {
        return TaskProgressUpdate::Text(line.clone());
    }
    TaskProgressUpdate::Signal(TaskProgressSignal {
        kind: TaskProgressKind::parse(&text(value, "kind").to_string()).unwrap(),
        message: text(value, "message"),
        user_summary: opt(value, "userSummary").and_then(Value::as_str).cloned(),
        reason: None,
        files: None,
        tool_names: None,
        delegation_type: None,
    })
}

fn update_value(update: &TaskProgressUpdate) -> Value {
    match update {
        TaskProgressUpdate::Text(line) => line.clone().into(),
        TaskProgressUpdate::Signal(s) => {
            let mut out = Object::new();
            out.insert("kind", s.kind.as_str());
            out.insert("message", s.message.clone());
            if let Some(v) = &s.user_summary {
                out.insert("userSummary", v.clone());
            }
            if let Some(v) = &s.reason {
                out.insert("reason", v.clone());
            }
            if let Some(files) = &s.files {
                let files: Vec<Value> = files.iter().map(|f| f.as_str().into()).collect();
                out.insert("files", files);
            }
            sort_keys(&Value::Object(out))
        }
    }
}

pub fn goal_tree(spec: &Value, start: f64) -> GoalTree {
    let mut nodes = GoalNodes::default();
    for n in arr(spec, "nodes") {
        let id = text(n, "id").to_string();
        nodes.set(
            id.as_str().into(),
            GoalNode {
                id: id.as_str().into(),
                parent_id: opt(n, "parentId")
                    .and_then(Value::as_str)
                    .map(|p| p.to_string().as_str().into()),
                task: text(n, "task"),
                depends_on: strings_of(n, "dependsOn")
                    .iter()
                    .map(|d| d.as_str().into())
                    .collect(),
                depth: num(n, "depth"),
                status: opt(n, "status")
                    .and_then(Value::as_str)
                    .and_then(|s| GoalStatus::parse(&s.to_string()))
                    .unwrap_or(GoalStatus::Pending),
                result: None,
                error: None,
                created_at: start,
                updated_at: start,
                started_at: None,
                completed_at: None,
                retry_count: None,
                redecomposition_count: None,
                review_status: None,
                review_iterations: None,
            },
        );
    }
    GoalTree {
        root_id: text(spec, "root").to_string().as_str().into(),
        session_id: "session".to_owned(),
        task_description: opt(spec, "task")
            .and_then(Value::as_str)
            .cloned()
            .unwrap_or_else(|| "a goal".into()),
        nodes,
        created_at: start,
        plan_summary: None,
    }
}

fn event_entry(name: &str, event: &TaskEvent) -> Vec<Value> {
    let mut entry: Vec<Value> = vec!["event".into(), name.into()];
    match event {
        TaskEvent::Created(task) => {
            entry.push(task.id.as_str().into());
            entry.push(task.prompt.clone().into());
        }
        other => {
            entry.push(other.task_id().into());
            match other {
                TaskEvent::Progress { message, .. } => entry.push(update_value(message)),
                TaskEvent::Completed { result, .. } | TaskEvent::Blocked { result, .. } => {
                    entry.push(result.clone().into());
                }
                TaskEvent::Failed { error, .. } => entry.push(error.clone().into()),
                TaskEvent::Status { status, .. } => entry.push(status.as_str().into()),
                _ => {}
            }
        }
    }
    entry
}

/// How many lines the logger wrote behind this place.
fn lines_after(path: &str, from: usize) -> f64 {
    let bytes = std::fs::read(path).unwrap_or_default();
    bytes
        .get(from..)
        .unwrap_or_default()
        .iter()
        .filter(|b| **b == b'\n')
        .count() as f64
}

/// The lines the logger wrote since the last call, without their time.
fn new_logs(path: &str, seen: &Cell<usize>) -> Vec<Value> {
    let all = std::fs::read(path).unwrap_or_default();
    let fresh = String::from_utf8(all.get(seen.get()..).unwrap_or_default().to_vec()).unwrap();
    seen.set(all.len());
    fresh
        .lines()
        .map(|line| {
            let mut entry = json::parse(line).unwrap();
            if let Value::Object(object) = &mut entry {
                *object = object
                    .iter()
                    .filter(|(k, _)| !matches!(k.to_string().as_str(), "timestamp" | "service"))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
            }
            sort_keys(&entry)
        })
        .collect()
}

async fn advance(ms: f64) {
    sb_rt::sleep(ms).await;
    for _ in 0..8 {
        sb_rt::set_immediate().await;
    }
}

fn rows(db: &Db, path: &str, sql: &'static str) -> Vec<Value> {
    let handle = db.open(path).unwrap();
    let found = db
        .with(&handle, move |c| sb_sqlite::all(c, sql, &[]))
        .unwrap();
    db.close(&handle).unwrap();
    found
        .into_iter()
        .map(|row| sort_keys(&Value::Object(row)))
        .collect()
}

const LEDGER_REFUSES: &str = "CREATE TRIGGER ledger_refuses BEFORE INSERT ON budget_entries BEGIN SELECT RAISE(ABORT, 'database is locked'); END";

/// Task ids by first appearance, times counted from the start of the scenario, folders masked.
fn normalize(value: Value, start: f64, dir: &str, root: Option<&str>) -> Value {
    // Each folder as the product resolves it (a drive, on Windows) and as JSON writes it; on Unix
    // that is its name.
    let masked = |text: String, folder: &str, mask: &str| {
        let resolved = std::path::absolute(folder).unwrap();
        let quoted = json::stringify(&Value::from(resolved.to_str().unwrap())).unwrap();
        text.replace(quoted.trim_matches('"'), mask)
            .replace(folder, mask)
    };
    let text = masked(json::stringify(&value).unwrap(), dir, "<dir>");
    let text = root.map_or(text.clone(), |root| masked(text, root, "<root>"));
    let chars: Vec<char> = text.chars().collect();
    let mut ids: Vec<String> = Vec::new();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let rest = &chars[i..];
        // Commit ids follow the time of the commit.
        let hex = |c: &char| matches!(c, '0'..='9' | 'a'..='f');
        if rest.len() >= 40
            && rest[..40].iter().all(hex)
            && !rest.get(40).is_some_and(hex)
            && (i == 0 || !hex(&chars[i - 1]))
        {
            out.push_str("<commit>");
            i += 40;
            continue;
        }
        let id = rest.len() >= 13
            && rest[..5] == ['t', 'a', 's', 'k', '_']
            && rest[5..13]
                .iter()
                .all(|c| matches!(c, '0'..='9' | 'a'..='f'));
        if id {
            let id: String = rest[..13].iter().collect();
            let at = ids
                .iter()
                .position(|known| *known == id)
                .unwrap_or_else(|| {
                    ids.push(id);
                    ids.len() - 1
                });
            out.push_str(&format!("T{at}"));
            i += 13;
            continue;
        }
        let time = rest.len() >= 13
            && rest[0] == '1'
            && ('5'..='9').contains(&rest[1])
            && rest[2..13].iter().all(char::is_ascii_digit)
            && !rest.get(13).is_some_and(char::is_ascii_digit)
            && (i == 0 || !(chars[i - 1].is_ascii_digit() || chars[i - 1] == '.'));
        if time {
            let n: f64 = rest[..13].iter().collect::<String>().parse().unwrap();
            if (n - start).abs() < 1e11 {
                out.push_str(&sb_js::number::number_to_string(n - start));
                i += 13;
                continue;
            }
        }
        out.push(rest[0]);
        i += 1;
    }
    json::parse(out.as_str()).unwrap()
}

/// One process of the executor: rebuilt by the `restart` operation.
struct Process {
    executor: BackgroundExecutor,
    manager: Rc<TaskManager>,
}

struct World {
    setup: Value,
    scene: Rc<Scene>,
    storage: Rc<TaskStorage>,
    goals: Option<Rc<GoalStorage>>,
    scripts: Rc<Scripts>,
    orchestrator: Rc<Host>,
    leases: Option<Rc<Leases>>,
    wallet: Option<Rc<Wallet>>,
    real_wallet: Option<Rc<UnifiedBudgetManager>>,
    daemon: Option<Rc<DaemonStorage>>,
    monitor: Rc<Monitor>,
    health: RefCell<ProviderHealthRegistry>,
    created: Rc<RefCell<Vec<String>>>,
}

impl World {
    fn boot(&self) -> Process {
        let setup = &self.setup;
        let trace = self.scene.trace.clone();
        let number = |key: &str| opt(setup, key).and_then(Value::as_number);
        let bus_on = flag(setup, "bus");
        let daemon = bus_on.then(|| {
            let bus = sb_rt::Bus::<DaemonEvent>::new(|_| {}, sb_rt::date_now);
            for name in ["goal:started", "goal:complete", "goal:failed"] {
                let trace = trace.clone();
                let listener: sb_rt::BusListener<DaemonEvent> = Rc::new(move |e| {
                    push(&trace, vec!["bus".into(), name.into(), daemon_payload(e)]);
                    sb_rt::Handled::Done(Ok(()))
                });
                bus.on(name, &listener);
            }
            bus
        });
        let mut options = BackgroundExecutorOptions::new(
            self.orchestrator.clone() as Rc<dyn IOrchestrator>,
            self.health.borrow().clone(),
        );
        options.concurrency_limit = number("concurrency");
        options.task_inactivity_timeout_ms = number("inactivity");
        options.stream_initial_timeout_ms = number("stream");
        options.project_path = self.scene.root.clone();
        options.goal_storage = self.goals.clone();
        options.decomposer = flag(setup, "decomposer").then(|| {
            GoalDecomposer::new(
                None,
                self.health.borrow().clone(),
                Rc::default(),
                DecomposerSettings::default(),
            )
        });
        options.daemon_event_bus = daemon;
        options.workspace_lease_manager = self.leases.clone().map(|l| l as _);
        options.runners = Some(Rc::new(Runners {
            scene: self.scene.clone(),
            scripts: self.scripts.clone(),
        }));
        let executor = BackgroundExecutor::new(options);
        let manager = TaskManager::new(
            self.storage.clone(),
            Rc::new(Scoped {
                executor: executor.clone(),
                monitor_scope: opt(setup, "monitorScope")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                estimates: estimates(setup),
            }) as Rc<dyn IBackgroundExecutor>,
            self.goals.clone(),
        );
        for name in [
            "created",
            "progress",
            "completed",
            "failed",
            "blocked",
            "cancelled",
            "paused",
            "status",
        ] {
            let event: &'static str = match name {
                "created" => "task:created",
                "progress" => "task:progress",
                "completed" => "task:completed",
                "failed" => "task:failed",
                "blocked" => "task:blocked",
                "cancelled" => "task:cancelled",
                "paused" => "task:paused",
                _ => "task:status",
            };
            let trace = trace.clone();
            let created = self.created.clone();
            manager.on(event, move |e| {
                if let TaskEvent::Created(task) = e {
                    created.borrow_mut().push(task.id.clone());
                }
                push(&trace, event_entry(name, e));
                Ok(())
            });
        }
        match opt(setup, "faults") {
            Some(faults) => {
                executor.set_task_manager(Rc::new(Faulty::new(manager.clone(), faults)));
            }
            None => executor.set_task_manager(manager.clone()),
        }
        if flag(setup, "tracker") {
            let storage = self.daemon.clone().unwrap();
            let config = DaemonBudgetConfig {
                daily_budget_usd: Some(1.0),
                warn_pct: 0.8,
                limit_scope: None,
            };
            executor.set_daemon_budget_tracker(Rc::new(BudgetTracker::new(storage, config)));
        }
        if let Some(wallet) = &self.real_wallet {
            executor.set_unified_budget_manager(wallet.clone());
        }
        if let Some(wallet) = &self.wallet {
            executor.set_unified_budget_manager(wallet.clone());
        }
        if flag(setup, "monitor") {
            executor.set_monitor_lifecycle(self.monitor.clone());
        }
        if bus_on {
            let bus = WorkspaceBus::new(|_| {}, sb_rt::date_now);
            for name in [
                "progress:narrative",
                "canvas:agent_draw",
                "monitor:dag_init",
            ] {
                let trace = trace.clone();
                let listener: sb_rt::BusListener<WorkspaceEvent> = Rc::new(move |e| {
                    push(
                        &trace,
                        vec!["bus".into(), name.into(), workspace_payload(e)],
                    );
                    sb_rt::Handled::Done(Ok(()))
                });
                bus.on(name, &listener);
            }
            executor.set_workspace_bus(bus);
        }
        {
            let trace = trace.clone();
            let throws = flag(setup, "listenerThrows");
            executor.set_workspace_committed_listener(Some(Rc::new(move |info| {
                let said = object(vec![
                    ("taskId", some(info.task_id.as_str())),
                    ("files", some(info.files as f64)),
                    ("deleted", some(info.deleted as f64)),
                ]);
                push(&trace, vec!["committed".into(), said]);
                if throws {
                    return Err(AppError::new("listener broke"));
                }
                Ok(())
            })));
        }
        let says = |key: &str| text(setup, key) == "throws";
        if opt(setup, "hook").is_some() {
            let trace = trace.clone();
            let throws = says("hook");
            executor.set_dev_knowledge_completion_hook(Rc::new(move |note| {
                let files: Vec<Value> = note
                    .touched_files
                    .iter()
                    .map(|f| f.as_str().into())
                    .collect();
                let said = object(vec![
                    ("goal", some(note.goal.clone())),
                    ("success", some(note.success)),
                    ("reason", note.reason.clone().map(Into::into)),
                    ("taskRunId", some(note.task_run_id.as_str())),
                    ("touchedFiles", some(files)),
                    ("iterationsUsed", some(note.iterations_used)),
                    ("errorCount", some(note.error_count)),
                ]);
                push(&trace, vec!["note".into(), said]);
                if throws {
                    return Err(AppError::new("hook broke"));
                }
                Ok(())
            }));
        }
        if opt(setup, "campaignDoc").is_some() {
            let throws = says("campaignDoc");
            executor.set_campaign_design_docs(Rc::new(move |_| {
                if throws {
                    return Err(AppError::new("no such campaign"));
                }
                Ok(RunDesignDoc {
                    text: Some("doc".into()),
                    path: Some("docs/gdd.md".into()),
                })
            }));
        }
        Process { executor, manager }
    }

    fn id(&self, value: &Value, key: &str) -> String {
        match value.get(key) {
            Some(Value::String(id)) => id.to_string(),
            _ => self
                .created
                .borrow()
                .get(num(value, key) as usize)
                .cloned()
                .unwrap_or_else(|| "task_missing".to_owned()),
        }
    }
}

fn down(health: &ProviderHealthRegistry, op: &Value) {
    let name = text(op, "name").to_string();
    let error = opt(op, "error")
        .and_then(Value::as_str)
        .map_or_else(|| "overloaded".to_owned(), ToString::to_string);
    match text(op, "how").to_string().as_str() {
        "recordQuotaExhausted" => health.record_quota_exhausted(&name, &error),
        _ => health.record_overloaded(&name, &error),
    }
}

pub async fn play(scenario: Value, log: String, trace: Trace) -> Value {
    sb_rt::use_virtual_time();
    let setup = opt(&scenario, "setup")
        .cloned()
        .unwrap_or(Value::Object(Object::new()));
    let temp = TempDir::new().unwrap();
    let dir = temp.path().to_owned();
    let start = sb_rt::date_now();
    let db = Db::spawn().unwrap();
    let seen = Cell::new(std::fs::read(&log).map_or(0, |bytes| bytes.len()));

    let tasks_path = temp.join("tasks.db");
    let storage = Rc::new(TaskStorage::new(db.clone(), tasks_path.clone()));
    storage.initialize().unwrap();
    let goals_path = temp.join("goals.db");
    let goals = (opt(&setup, "goals").and_then(Value::as_bool) != Some(false)).then(|| {
        let mut goals =
            GoalStorage::new(db.clone(), goals_path.clone()).with_strada_home(dir.clone());
        goals.initialize().unwrap();
        Rc::new(goals)
    });
    let project = flag(&setup, "git").then(ProjectDir::new);
    let root = project.as_ref().map(|project| {
        let root = project.0.clone();
        git(&root, &["init", "-q", "-b", "main"]);
        for (key, value) in [
            ("user.email", "a@example.invalid"),
            ("user.name", "a"),
            ("commit.gpgsign", "false"),
        ] {
            git(&root, &["config", key, value]);
        }
        git(&root, &["commit", "-q", "--allow-empty", "-m", "base"]);
        root
    });
    let scene = Rc::new(Scene {
        trace: trace.clone(),
        dir: dir.clone(),
        root: root.clone(),
        start,
    });
    let orchestrator = Rc::new(Host {
        tool_ran: RefCell::default(),
        admitter: opt(&setup, "admission").map(|_| {
            Rc::new(Admitter {
                scene: scene.clone(),
                scripts: Scripts::new(&setup, "admission"),
            }) as _
        }),
    });
    let leases = opt(&setup, "leases").map(|leases| {
        Rc::new(Leases {
            scene: scene.clone(),
            setup: leases.clone(),
            count: Cell::new(0),
        })
    });
    let wallet = opt(&setup, "wallet").map(|w| Rc::new(Wallet::new(scene.clone(), w)));
    let real = opt(&setup, "realWallet");
    let daemon = (real.is_some() || flag(&setup, "tracker"))
        .then(|| Rc::new(DaemonStorage::open(&temp.join("daemon.db"))));
    if flag(&setup, "ledgerRefuses") {
        sb_sqlite::open_database(&temp.join("daemon.db"))
            .and_then(|db| sb_sqlite::exec(&db, LEDGER_REFUSES))
            .unwrap();
    }
    let real_wallet = real.map(|env| {
        let env = env.clone();
        Rc::new(UnifiedBudgetManager::new(
            daemon.clone().unwrap(),
            Rc::new(fakes::BudgetBus(scene.clone())),
            Some(Rc::new(move |name: &str| {
                opt(&env, name)
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
            })),
            BudgetProcessOptions::default(),
        ))
    });
    let new_health =
        || ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    let world = World {
        setup: setup.clone(),
        scene: scene.clone(),
        storage: storage.clone(),
        goals: goals.clone(),
        scripts: Rc::new(Scripts::new(&setup, "runs")),
        orchestrator,
        leases,
        wallet,
        real_wallet,
        daemon: daemon.clone(),
        monitor: Rc::new(Monitor {
            scene: scene.clone(),
        }),
        health: RefCell::new(new_health()),
        created: Rc::default(),
    };
    let mut process = world.boot();
    let mut envelopes: LinkedHashMap<String, AbortController> = LinkedHashMap::new();
    let mut replay: Option<sb_rt::Task<Result<bool, AppError>>> = None;
    let mut lock: Option<ProjectWriteLockHandle> = None;

    let mut steps: Vec<Value> = Vec::new();
    for op in arr(&scenario, "ops") {
        trace.borrow_mut().clear();
        let name = text(op, "op").to_string();
        let mut logs: Vec<Value> = Vec::new();
        let ticks = num(op, "ticks");
        if ticks > 0.0 {
            let (trace, log, from) = (trace.clone(), log.clone(), seen.get());
            sb_rt::start(async move {
                for i in 1..=ticks as u32 {
                    sb_rt::yield_now().await;
                    let entry: Vec<Value> = vec![
                        "tick".into(),
                        f64::from(i).into(),
                        lines_after(&log, from).into(),
                        (trace.borrow().len() as f64).into(),
                    ];
                    push(&trace, entry);
                }
            });
        }
        let manager = process.manager.clone();
        let executor = process.executor.clone();
        let threw = |message: String| push(&trace, vec!["threw".into(), message.as_str().into()]);
        match name.as_str() {
            "submit" => {
                let created = world.created.borrow().clone();
                let opts = options(opt(op, "options").unwrap_or(&Value::Null), &created, start);
                let chat = opt(op, "chat")
                    .and_then(Value::as_str)
                    .map_or_else(|| "c1".to_owned(), ToString::to_string);
                let channel = opt(op, "channel")
                    .and_then(Value::as_str)
                    .map_or_else(|| "web".to_owned(), ToString::to_string);
                if let Err(e) = manager.submit(&chat, &channel, &text(op, "prompt"), opts) {
                    threw(e.message().to_string());
                }
            }
            "submitMany" => {
                let mut failed = Value::Null;
                for i in 0..num(op, "count") as usize {
                    let prompt: JsString = format!("{} {i}", text(op, "prompt")).as_str().into();
                    if let Err(e) = manager.submit(
                        &format!("m{i}"),
                        "web",
                        &prompt,
                        options(&Value::Null, &[], start),
                    ) {
                        failed = vec![
                            Value::from(i as f64),
                            e.message().to_string().as_str().into(),
                        ]
                        .into();
                    }
                }
                let runs = trace
                    .borrow()
                    .iter()
                    .filter(|t| {
                        t.as_array().is_some_and(|t| {
                            t[0].as_str()
                                .is_some_and(|s| s.units() == JsString::from("run").units())
                        })
                    })
                    .count();
                trace.borrow_mut().clear();
                push(
                    &trace,
                    vec!["submittedMany".into(), failed, (runs as f64).into()],
                );
                logs.extend(new_logs(&log, &seen).into_iter().filter(|l| {
                    l.get("level")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.units() == JsString::from("error").units())
                }));
            }
            "cancel" => {
                let reason = opt(op, "reason")
                    .and_then(Value::as_str)
                    .and_then(|r| TaskCancelReason::parse(&r.to_string()));
                if let Err(e) = manager.cancel(&world.id(op, "t"), reason) {
                    threw(e.message().to_string());
                }
            }
            "advance" => advance(num(op, "ms")).await,
            "pause" => executor.pause_conversation(&text(op, "key").to_string()),
            "resume" => {
                if let Err(e) = executor.resume_conversation(&text(op, "key").to_string()) {
                    threw(e.message.to_string());
                }
            }
            "running" => push(
                &trace,
                vec!["running".into(), executor.has_running_tasks().into()],
            ),
            "shutdown" => {
                let done = Rc::new(Cell::new(false));
                let flagged = done.clone();
                let closing = executor.clone();
                sb_rt::start(async move {
                    if closing.shutdown().await.is_ok() {
                        flagged.set(true);
                    }
                });
                advance(opt(op, "ms").and_then(Value::as_number).unwrap_or(1.0)).await;
                push(&trace, vec!["shutdownDone".into(), done.get().into()]);
            }
            "restart" => {
                // The process ends: its timers go with it.
                process.executor.abandon_timers();
                process = world.boot();
            }
            "providerDown" => down(&world.health.borrow(), op),
            "providerUp" => world
                .health
                .borrow()
                .record_success(&text(op, "name").to_string(), SuccessKind::Real),
            "wallet" => world
                .wallet
                .as_ref()
                .unwrap()
                .assign(opt(op, "set").unwrap()),
            "status" => {
                let status = manager.get_status(&world.id(op, "t")).unwrap();
                let status: Value =
                    status.map_or(Value::Null, |t| TaskStatus::as_str(t.status).into());
                push(&trace, vec!["status".into(), status]);
            }
            // The three below are not recorded: the fault-injection cases use them.
            "yield" => {
                for _ in 0..num(op, "n") as usize {
                    sb_rt::yield_now().await;
                }
            }
            "sleep" => match num(op, "ms") {
                // No time passes, as in the recorder's `advance(0)`.
                0.0 => {
                    for _ in 0..8 {
                        sb_rt::set_immediate().await;
                    }
                }
                ms => advance(ms).await,
            },
            "envelope" => {
                let controller = AbortController::new();
                let run = text(op, "run").to_string();
                envelopes.insert(run.clone(), controller.clone());
                let (op, dir, trace) = (op.clone(), dir.clone(), trace.clone());
                let (host, leases) = (world.orchestrator.clone(), world.leases.clone());
                let executor = executor.clone();
                sb_rt::start(async move {
                    let lease = if flag(&op, "callerLease") {
                        let request = WorkspaceLeaseRequest {
                            label: Some("caller".into()),
                            worker_id: None,
                            force_temp_copy: false,
                            source_root: None,
                        };
                        Some(leases.unwrap().acquire_lease(request).await.unwrap())
                    } else {
                        None
                    };
                    let told = trace.clone();
                    let on_progress: ProgressSink = Rc::new(move |update| {
                        let said = update_value(&update);
                        push(&told, vec!["envelopeProgress".into(), said]);
                    });
                    let signal = controller.signal().clone();
                    let params = envelope(&op, signal, on_progress, lease, &dir);
                    let entry = match executor.run_worker_envelope(host, params).await {
                        Ok(done) => {
                            let result = done.worker_result.unwrap();
                            vec![
                                "envelope".into(),
                                run.as_str().into(),
                                done.output.into(),
                                result.status.as_str().into(),
                                result.reason.map_or(Value::Null, Into::into),
                            ]
                        }
                        Err(e) => {
                            vec![
                                "envelopeThrew".into(),
                                run.as_str().into(),
                                e.message.into(),
                            ]
                        }
                    };
                    push(&trace, entry);
                });
            }
            "abortEnvelope" => envelopes[&text(op, "run").to_string()].abort(AbortReason::Aborted),
            "tool" => {
                let ran = world.orchestrator.tool_ran.borrow().clone();
                ran.unwrap()();
            }
            "liveness" => notify_task_liveness(&text(op, "chat").to_string()),
            "attachMonitor" => executor.set_monitor_lifecycle(world.monitor.clone()),
            "replay" => {
                let carried = sb_rt::Task::pending();
                replay = Some(carried.clone());
                let id = world.id(op, "t");
                sb_rt::start(async move {
                    let _ = replay_by_hand(manager, id, || async move {
                        Ok(ReplayStart::Resumed { carried })
                    })
                    .await;
                });
            }
            "replayed" => replay.take().unwrap().settle(Ok(flag(op, "carried"))),
            "repo" => change_repo(root.as_deref().unwrap(), op),
            "lock" => {
                let root = root.as_deref().unwrap();
                lock = Some(acquire_project_write_lock(root, LockOptions::default()).await);
            }
            "unlock" => lock.take().unwrap().release(),
            "vanish" => {
                let lease = num(op, "lease");
                let _ = std::fs::remove_dir_all(format!("{dir}/lease-{lease}"));
                if let Err(e) = executor.reap_now() {
                    threw(e.message.to_string());
                }
            }
            other => panic!("unknown op {other}"),
        }
        // Real subprocesses (git) finish in real time, before anything is read.
        for _ in 0..(num(op, "io") / 10.0) as usize {
            std::thread::sleep(std::time::Duration::from_millis(10));
            sb_rt::set_immediate().await;
        }
        // `still`: the next operation meets the run where this one left it.
        if !flag(op, "still") {
            advance(1.0).await;
        }
        if name != "submitMany" {
            logs.extend(new_logs(&log, &seen));
        } else {
            seen.set(std::fs::read(&log).map_or(0, |bytes| bytes.len()));
        }
        // The length of a text that names this machine's folder; the text itself is in the trace.
        if arr(&scenario, "ops")
            .iter()
            .any(|o| text(o, "op").units() == JsString::from("vanish").units())
        {
            for line in &mut logs {
                if let Value::Object(object) = line {
                    *object = object
                        .iter()
                        .filter(|(k, _)| k.units() != JsString::from("resultLength").units())
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                }
            }
        }
        let entry: Object = [
            ("op", Value::from(name.as_str())),
            ("trace", trace.borrow().clone().into()),
            ("logs", logs.into()),
        ]
        .into_iter()
        .collect();
        steps.push(Value::Object(entry));
    }

    let tasks = rows(&db, &tasks_path, "SELECT * FROM tasks ORDER BY rowid");
    let progress = rows(
        &db,
        &tasks_path,
        "SELECT task_id, message, timestamp FROM task_progress ORDER BY id",
    );
    let goal_rows = if goals.is_some() {
        rows(
            &db,
            &goals_path,
            "SELECT root_id, status FROM goal_trees ORDER BY rowid",
        )
    } else {
        Vec::new()
    };
    let subjects = |args: &[&str], merges: bool| -> Vec<Value> {
        let Some(root) = &root else { return Vec::new() };
        let mut lines: Vec<String> = git(root, args)
            .split('\n')
            .filter(|s| !s.is_empty() && (merges || !s.starts_with("Merge")))
            .map(ToOwned::to_owned)
            .collect();
        lines.sort();
        lines.into_iter().map(|s| s.as_str().into()).collect()
    };
    let mut result: Object = [
        ("steps", Value::from(steps)),
        ("tasks", tasks.into()),
        ("progress", progress.into()),
        ("goals", goal_rows.into()),
        (
            "branches",
            subjects(&["log", "--all", "--format=%s", "--topo-order"], true).into(),
        ),
        (
            "merged",
            subjects(&["log", "main", "--format=%s"], false).into(),
        ),
    ]
    .into_iter()
    .collect();
    if daemon.is_some() {
        let path = temp.join("daemon.db");
        let spent = "SELECT cost_usd, model, tokens_in, tokens_out, trigger_name, agent_id, source, task_id, campaign_id FROM budget_entries ORDER BY id";
        result.insert("spent", rows(&db, &path, spent));
        let reserved =
            "SELECT source, source_id, estimate_usd, charged_usd FROM budget_reservations";
        result.insert("reserved", rows(&db, &path, reserved));
    }
    normalize(Value::Object(result), start, &dir, root.as_deref())
}

/// `setup.estimates`, each value as `Number()` reads it.
fn estimates(setup: &Value) -> Vec<(String, f64)> {
    let Some(map) = opt(setup, "estimates").and_then(Value::as_object) else {
        return Vec::new();
    };
    map.iter()
        .map(|(tag, value)| {
            let own = value.as_str().map_or_else(
                || sb_replay::to_number(value),
                |text| sb_js::number::to_number(&text.to_string_lossy()),
            );
            (tag.to_string_lossy(), own)
        })
        .collect()
}
