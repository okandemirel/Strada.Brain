//! The Rust twin of `play` in `record-world.ts`.

mod stubs;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_config::config::config_types::types::tasks::{
    EscalationPolicy, InteractionConfig, InteractionMode,
};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::UserContent;
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage,
};
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_contracts::tasks::types::{
    SupervisorMode, Task, TaskCancelReason, TaskProgressKind, TaskProgressSignal,
    TaskProgressUpdate, TaskStatus, TaskWorkspacePolicy,
};
use sb_goals::goals::goal_storage::GoalStorage;
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_memory::memory::unified::user_profile_store::UserProfileStore;
use sb_providers::agents::providers::provider_health::CredentialBenchEvent;
use sb_records::checkpoint_store::{Checkpoint, CheckpointStage, TaskCheckpointStore};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_records::tasks::task_storage::TaskStorage;
use sb_replay::{TempDir, number};
use sb_security::security::dm_policy::DMPolicy;
use sb_sqlite::Db;
use sb_tasks::tasks::autonomous_command::{AutonomousCommandDeps, run_autonomous_command};
use sb_tasks::tasks::lineage_state::{Row, lineage_cancelled};
use sb_tasks::tasks::message_router::{MessageRouter, MessageRouterOptions};
use sb_tasks::tasks::mission_wake::stale_wake_reason;
use sb_tasks::tasks::pending_question::{ReplyFrom, continuation_for};
use sb_tasks::tasks::progress_reporter::{ProgressReporter, StagedRunResponses};
use sb_tasks::tasks::provider_bench_notice::announce_credential_bench;
use sb_tasks::tasks::task_manager::{SubmitOptions, TaskEvent, TaskManager};
use sb_turn::agents::orchestrator_write_gate::ChatWork;
use sb_verify::agents::write_judge::TrustKind;

use crate::common::{arr, fixture, flag, num, obj, opt, strings, text};
pub use stubs::Trace;
use stubs::{Campaign, Executor, Handler, Heartbeat, Reactions, Stub, push};

fn said(value: &Value, key: &str) -> Option<String> {
    opt(value, key)
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

fn str_of(value: &Value, key: &str) -> String {
    text(value, key).to_string()
}

fn texts(value: &Value, key: &str) -> Vec<JsString> {
    arr(value, key)
        .iter()
        .map(|v| v.as_str().unwrap().clone())
        .collect()
}

fn names(value: &Value, key: &str) -> Vec<String> {
    texts(value, key).iter().map(ToString::to_string).collect()
}

/// The fields `summary` of the recorder keeps, in its order.
pub fn summary(task: &Task) -> Value {
    let mut out = Object::new();
    macro_rules! put {
        ($name:literal, $value:expr) => {
            out.insert($name, $value)
        };
    }
    macro_rules! maybe {
        ($name:literal, $value:expr) => {
            if let Some(v) = $value {
                out.insert($name, v);
            }
        };
    }
    put!("id", task.id.as_str());
    put!("chatId", task.chat_id.as_str());
    put!("channelType", task.channel_type.as_str());
    maybe!("conversationId", task.conversation_id.as_deref());
    maybe!("userId", task.user_id.as_deref());
    maybe!("goalRootId", task.goal_root_id.as_deref());
    maybe!("agentId", task.agent_id.as_deref());
    maybe!("campaignId", task.campaign_id.as_deref());
    put!("title", task.title.clone());
    put!("status", task.status.as_str());
    put!("prompt", task.prompt.clone());
    maybe!("result", task.result.clone());
    maybe!("error", task.error.clone());
    put!("createdAt", task.created_at);
    put!("updatedAt", task.updated_at);
    maybe!("cancelReason", task.cancel_reason.map(|r| r.as_str()));
    maybe!("completedAt", task.completed_at);
    maybe!("parentId", task.parent_id.as_deref());
    maybe!("origin", task.origin.map(|o| o.as_str()));
    maybe!("triggerName", task.trigger_name.as_deref());
    maybe!("workspacePolicy", task.workspace_policy.map(|p| p.as_str()));
    maybe!("supervisorMode", task.supervisor_mode.map(|m| m.as_str()));
    maybe!("forceSharedPlanning", task.force_shared_planning);
    maybe!(
        "userContent",
        task.user_content.as_ref().map(|c| match c {
            UserContent::Text(t) => t.clone(),
            UserContent::Blocks(_) => "blocks".into(),
        })
    );
    if !task.progress.is_empty() {
        let lines: Vec<JsString> = task.progress.iter().map(|p| p.message.clone()).collect();
        put!("progress", strings(&lines));
    }
    if let Some(attachments) = &task.attachments {
        let all: Vec<Value> = attachments.iter().map(|a| a.name.as_str().into()).collect();
        put!("attachments", all);
    }
    if let Some(tree) = &task.goal_tree {
        let nodes: Vec<Value> = tree
            .nodes
            .iter()
            .map(|(id, node)| {
                Value::from(vec![Value::from(id.as_str()), node.status.as_str().into()])
            })
            .collect();
        put!(
            "goalTree",
            vec![Value::from(tree.root_id.as_str()), nodes.into()]
        );
    }
    if task.orchestrator.is_some() {
        put!("orchestrator", true);
    }
    Value::Object(out)
}

fn maybe_summary(task: Option<Task>) -> Value {
    task.as_ref().map_or(Value::Null, summary)
}

fn summaries(tasks: &[Task]) -> Value {
    tasks.iter().map(summary).collect::<Vec<_>>().into()
}

fn progress_update(value: &Value) -> TaskProgressUpdate {
    if let Some(line) = value.as_str() {
        return TaskProgressUpdate::Text(line.clone());
    }
    let kind = str_of(value, "kind");
    TaskProgressUpdate::Signal(TaskProgressSignal {
        kind: TaskProgressKind::parse(&kind).unwrap(),
        message: text(value, "message"),
        user_summary: opt(value, "userSummary").and_then(Value::as_str).cloned(),
        reason: None,
        files: opt(value, "files").map(|_| names(value, "files")),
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
            if let Some(files) = &s.files {
                let files: Vec<Value> = files.iter().map(|f| f.as_str().into()).collect();
                out.insert("files", files);
            }
            Value::Object(out)
        }
    }
}

fn event_entry(name: &str, event: &TaskEvent) -> Vec<Value> {
    let mut entry: Vec<Value> = vec!["event".into(), name.into()];
    match event {
        TaskEvent::Created(task) => entry.push(summary(task)),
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

struct Staged {
    trace: Trace,
    footers: Value,
    created: Rc<RefCell<Vec<String>>>,
}

impl StagedRunResponses for Staged {
    fn take_for_run(&self, run_id: &str) -> Option<RunResponse> {
        push(&self.trace, vec!["takeForRun".into(), run_id.into()]);
        let index = self.created.borrow().iter().position(|id| id == run_id)?;
        let footer = opt(&self.footers, &index.to_string())?
            .as_str()?
            .to_string();
        Some(RunResponse {
            attribution: ResponseAttribution {
                instinct_ids: vec!["i1".to_owned()],
                warned_rules: Vec::new(),
                run_id: Some(run_id.to_owned()),
                requester_user_id: None,
            },
            footer,
        })
    }
}

use sb_contracts::learning::feedback::response_attribution::{ResponseAttribution, RunResponse};

fn tree(op: &Value, start: f64) -> GoalTree {
    let mut nodes = GoalNodes::default();
    for n in arr(op, "nodes") {
        let id = str_of(n, "id");
        nodes.set(
            id.as_str().into(),
            GoalNode {
                id: id.as_str().into(),
                parent_id: said(n, "parentId").map(|p| p.as_str().into()),
                task: text(n, "task"),
                depends_on: names(n, "dependsOn")
                    .iter()
                    .map(|d| d.as_str().into())
                    .collect(),
                depth: num(n, "depth"),
                status: GoalStatus::parse(&said(n, "status").unwrap_or_else(|| "pending".into()))
                    .unwrap(),
                result: opt(n, "result").and_then(Value::as_str).cloned(),
                error: opt(n, "error").and_then(Value::as_str).cloned(),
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
        root_id: str_of(op, "root").as_str().into(),
        session_id: "session".to_owned(),
        task_description: "a goal".into(),
        nodes,
        created_at: start,
        plan_summary: None,
    }
}

fn attachments(value: &Value) -> Option<Vec<Attachment>> {
    opt(value, "attachments").map(|_| {
        names(value, "attachments")
            .into_iter()
            .map(|name| Attachment {
                r#type: AttachmentType::File,
                name,
                url: None,
                data: None,
                mime_type: None,
                size: None,
            })
            .collect()
    })
}

struct NoOrchestrator;

impl IOrchestrator for NoOrchestrator {
    fn create_agent_core_port(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no port"))
    }
    fn get_agent_core_clock(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no clock"))
    }
}

struct World {
    trace: Trace,
    storage: Rc<TaskStorage>,
    goals: Option<Rc<GoalStorage>>,
    checkpoints: Rc<TaskCheckpointStore>,
    executor: Rc<Executor>,
    reactions: Rc<Reactions>,
    created: Rc<RefCell<Vec<String>>>,
    setup: Value,
}

impl World {
    fn manager(&self) -> Rc<TaskManager> {
        let manager = TaskManager::new(
            self.storage.clone(),
            self.executor.clone(),
            self.goals.clone(),
        );
        *self.reactions.manager.borrow_mut() = Rc::downgrade(&manager);
        self.listen(&manager);
        if opt(&self.setup, "checkpoints").and_then(Value::as_bool) != Some(false) {
            manager.set_checkpoint_store(self.checkpoints.clone());
        }
        manager
    }

    fn listen(&self, manager: &TaskManager) {
        const EVENTS: [(&str, &str); 8] = [
            ("created", "task:created"),
            ("progress", "task:progress"),
            ("completed", "task:completed"),
            ("failed", "task:failed"),
            ("blocked", "task:blocked"),
            ("cancelled", "task:cancelled"),
            ("paused", "task:paused"),
            ("status", "task:status"),
        ];
        for (name, event) in EVENTS {
            let trace = self.trace.clone();
            let created = self.created.clone();
            let reactions = self.reactions.clone();
            manager.on(event, move |e| {
                if let TaskEvent::Created(task) = e {
                    created.borrow_mut().push(task.id.clone());
                }
                push(&trace, event_entry(name, e));
                reactions.to(name, Some(e.task_id()))
            });
        }
        let wanted = |key: &str| {
            let chosen = names(&self.setup, key);
            EVENTS
                .into_iter()
                .filter(move |(name, _)| chosen.iter().any(|c| c == name))
                .collect::<Vec<_>>()
        };
        let mut throwing = wanted("throwingListeners");
        let order = names(&self.setup, "throwingListeners");
        throwing.sort_by_key(|(name, _)| order.iter().position(|o| o == name));
        for (name, event) in throwing {
            let trace = self.trace.clone();
            manager.on(event, move |_| {
                push(&trace, vec!["listener throws".into(), name.into()]);
                Err(AppError::new(format!("listener of {name}")))
            });
        }
        for (name, event) in wanted("lateListeners") {
            let trace = self.trace.clone();
            manager.on(event, move |_| {
                push(&trace, vec!["late listener".into(), name.into()]);
                Ok(())
            });
        }
        let trace = self.trace.clone();
        manager.once("task:completed", move |_| {
            push(&trace, vec!["once completed".into()]);
            Ok(())
        });
    }

    fn id(&self, value: &Value, key: &str) -> String {
        match value.get(key) {
            Some(Value::String(id)) => id.to_string(),
            _ => {
                let at = num(value, key) as usize;
                let created = self.created.borrow();
                let known = if created.is_empty() {
                    self.storage
                        .load_incomplete(Default::default())
                        .unwrap()
                        .into_iter()
                        .map(|t| t.id)
                        .collect()
                } else {
                    created.clone()
                };
                known
                    .get(at)
                    .cloned()
                    .unwrap_or_else(|| "task_missing".to_owned())
            }
        }
    }
}

/// The rows of a query, on a connection of its own.
fn rows(db: &Db, path: &str, sql: &'static str) -> Vec<Value> {
    let handle = db.open(path).unwrap();
    let found = db
        .with(&handle, move |c| sb_sqlite::all(c, sql, &[]))
        .unwrap_or_default();
    db.close(&handle).unwrap();
    found.into_iter().map(Value::Object).collect()
}

fn execute(db: &Db, path: &str, sql: String) {
    let handle = db.open(path).unwrap();
    db.with(&handle, move |c| sb_sqlite::exec(c, &sql)).unwrap();
    db.close(&handle).unwrap();
}

/// Task ids by first appearance, times counted from the start of the scenario.
fn normalize(value: Value, start: f64) -> Value {
    let text = json::stringify(&value).unwrap();
    let chars: Vec<char> = text.chars().collect();
    let mut ids: Vec<String> = Vec::new();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let rest = &chars[i..];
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
                out.push_str(&format!("{}", n - start));
                i += 13;
                continue;
            }
        }
        out.push(rest[0]);
        i += 1;
    }
    json::parse(out.as_str()).unwrap()
}

fn sort_keys(value: &Value) -> Value {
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

/// How many lines the logger wrote behind this place.
fn lines_after(path: &str, from: usize) -> f64 {
    let bytes = std::fs::read(path).unwrap_or_default();
    bytes[from..].iter().filter(|byte| **byte == b'\n').count() as f64
}

/// The lines the logger wrote since the last call, without their time.
fn new_logs(path: &str, seen: &Cell<usize>) -> Value {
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
        .collect::<Vec<_>>()
        .into()
}

fn outcome(result: Result<Option<Value>, String>, trace: &Trace) {
    match result {
        Ok(Some(value)) => push(trace, vec!["ret".into(), value]),
        Ok(None) => {}
        Err(message) => push(trace, vec!["threw".into(), message.as_str().into()]),
    }
}

/// Moves the clock and lets everything that is due by then run, as its twin does.
async fn advance(ms: f64) {
    sb_rt::sleep(ms).await;
    for _ in 0..8 {
        sb_rt::set_immediate().await;
    }
}

/// What the operations that are one async call need.
#[derive(Clone)]
struct Calls {
    router: Option<Rc<MessageRouter>>,
    channel: Rc<Stub>,
    dm_policy: Rc<DMPolicy>,
    profiles: Rc<UserProfileStore>,
    heartbeat: Rc<Heartbeat>,
    chat_work: ChatWork,
}

impl Calls {
    /// The operations that are one async call, not started yet.
    fn begin(
        &self,
        op: &Value,
        manager: Rc<TaskManager>,
    ) -> sb_contracts::LocalFuture<'static, Result<Option<Value>, String>> {
        match str_of(op, "op").as_str() {
            "say" => {
                let msg = IncomingMessage {
                    channel_type: ChannelType::from(
                        said(op, "channel").unwrap_or_else(|| "web".into()).as_str(),
                    ),
                    chat_id: said(op, "chat").unwrap_or_else(|| "c1".into()),
                    conversation_id: said(op, "conversation"),
                    monitor_scope: None,
                    user_id: said(op, "user").unwrap_or_else(|| "ann".into()),
                    text: text(op, "text"),
                    attachments: attachments(op),
                    reply_to: None,
                    reply_token: None,
                    timestamp: 0.0,
                };
                let router = self.router.clone().unwrap();
                let pre = flag(op, "pre");
                Box::pin(async move {
                    if pre {
                        router
                            .pre_route(msg)
                            .await
                            .map(|v| Some(v.into()))
                            .map_err(|e| e.message)
                    } else {
                        router
                            .route(msg)
                            .await
                            .map(|()| None)
                            .map_err(|e| e.message)
                    }
                })
            }
            "autonomous" => {
                let with_store = !flag(op, "noStore");
                let deps = Rc::new(AutonomousCommandDeps {
                    channel: self.channel.clone(),
                    dm_policy: with_store.then(|| self.dm_policy.clone()),
                    user_profile_store: with_store.then(|| self.profiles.clone() as _),
                    identity_key: "identity".to_owned(),
                    default_enabled: flag(op, "defaultEnabled"),
                    default_hours: opt(op, "defaultHours")
                        .and_then(Value::as_number)
                        .unwrap_or(24.0),
                    heartbeat_loop: (!flag(op, "noHeartbeat")).then(|| self.heartbeat.clone() as _),
                    chat_work: self.chat_work.clone(),
                });
                let chat = said(op, "chat").unwrap_or_else(|| "c1".into());
                let (args, user) = (names(op, "args"), said(op, "user"));
                Box::pin(async move {
                    run_autonomous_command(deps, chat, args, user)
                        .await
                        .map(|()| None)
                        .map_err(|e| e.message)
                })
            }
            "bench" => {
                let e = opt(op, "event").unwrap();
                let event = CredentialBenchEvent {
                    provider: str_of(e, "provider"),
                    reason: text(e, "reason"),
                    benched_for_ms: num(e, "benchedForMs"),
                    continuing_on: e
                        .get("continuingOn")
                        .map(|v| v.as_str().map(ToString::to_string)),
                };
                let channel = self.channel.clone();
                Box::pin(async move {
                    announce_credential_bench(&*channel, &*manager, &event)
                        .await
                        .map(|()| None)
                        .map_err(|e| e.message)
                })
            }
            other => panic!("unknown op {other}"),
        }
    }
}

pub async fn play(scenario: Value, log: String, trace: Trace) -> Value {
    sb_rt::use_virtual_time();
    let setup = opt(&scenario, "setup")
        .cloned()
        .unwrap_or(Value::Object(Object::new()));
    let temp = TempDir::new().unwrap();
    let path = |name: &str| temp.join(name);
    let home = temp.path().to_owned();
    let start = sb_rt::date_now();
    let db = Db::spawn().unwrap();
    let chat = chat_work_store(&db).unwrap();
    chat.reset_trust("ann").unwrap();
    let chat_work: ChatWork = {
        let db = db.clone();
        Rc::new(move || chat_work_store(&db).map_err(|e| AppError::new(e.to_string())))
    };
    let seen = Cell::new(std::fs::read(&log).map_or(0, |bytes| bytes.len()));

    let tasks_path = path("tasks.db");
    if let Some(recorded) = said(&setup, "database") {
        std::fs::copy(fixture(&recorded), &tasks_path).unwrap();
        let latest = rows(&db, &tasks_path, "SELECT MAX(updated_at) AS t FROM tasks");
        let shift = start - num(&latest[0], "t") - 1000.0;
        execute(
            &db,
            &tasks_path,
            format!(
                "UPDATE tasks SET created_at = created_at + {shift}, updated_at = updated_at + {shift}, \
                 completed_at = completed_at + {shift}; UPDATE task_progress SET timestamp = timestamp + {shift}"
            ),
        );
    }
    let storage = Rc::new(TaskStorage::new(db.clone(), tasks_path.clone()));
    storage.initialize().unwrap();
    let goals = (opt(&setup, "goalStorage").and_then(Value::as_bool) != Some(false)).then(|| {
        let mut goals =
            GoalStorage::new(db.clone(), path("goals.db")).with_strada_home(home.clone());
        goals.initialize().unwrap();
        Rc::new(goals)
    });
    let checkpoints = {
        let mut store = TaskCheckpointStore::new(db.clone(), path("checkpoints.db"))
            .with_strada_home(home.clone());
        store.initialize().unwrap();
        Rc::new(store)
    };
    let reactions = Rc::new(Reactions::new(trace.clone(), &setup));
    let executor = Rc::new(Executor {
        trace: trace.clone(),
        reactions: reactions.clone(),
        failing: names(&setup, "executorThrows").into_iter().collect(),
        sinks: RefCell::default(),
        throws: Cell::new(0),
    });
    let world = World {
        trace: trace.clone(),
        storage: storage.clone(),
        goals: goals.clone(),
        checkpoints: checkpoints.clone(),
        executor: executor.clone(),
        created: reactions.created.clone(),
        reactions: reactions.clone(),
        setup: setup.clone(),
    };
    let mut manager = world.manager();

    let channel_setup = opt(&setup, "channel").cloned().unwrap_or(Value::Null);
    let pace = opt(&channel_setup, "pace").cloned().unwrap_or(Value::Null);
    let channel = Rc::new(Stub {
        trace: trace.clone(),
        reactions: reactions.clone(),
        ticks: Cell::new(num(&pace, "ticks")),
        ms: Cell::new(num(&pace, "ms")),
        system: flag(&channel_setup, "system"),
        rich: flag(&channel_setup, "rich"),
        stream: flag(&channel_setup, "stream"),
        no_stream_id: flag(&channel_setup, "noStreamId"),
        failing: RefCell::new(names(&channel_setup, "fail").into_iter().collect()),
        streams: Cell::new(0),
    });
    let handler = Rc::new(Handler {
        trace: trace.clone(),
        reactions: reactions.clone(),
        ..Handler::default()
    });
    let campaign = Rc::new(Campaign {
        trace: trace.clone(),
        ..Campaign::default()
    });
    let metrics = Rc::new(MetricsCollector::new());
    let mut router = opt(&setup, "router").map(|r| {
        let router = MessageRouter::new(
            manager.clone(),
            handler.clone(),
            (!flag(r, "noChannel")).then(|| channel.clone() as _),
            &names(r, "notices"),
            MessageRouterOptions {
                burst_window_ms: opt(r, "burstWindowMs")
                    .and_then(Value::as_number)
                    .unwrap_or(100.0),
                max_burst_messages: opt(r, "maxBurstMessages")
                    .and_then(Value::as_number)
                    .unwrap_or(3.0),
                metrics: Some(metrics.clone()),
            },
            chat_work.clone(),
        );
        if flag(r, "campaign") {
            router.set_campaign_manager(campaign.clone());
        }
        router
    });
    let reporter = opt(&setup, "reporter").map(|r| {
        let interaction = opt(r, "interaction").map(|i| InteractionConfig {
            mode: match str_of(i, "mode").as_str() {
                "silent-first" => InteractionMode::SilentFirst,
                "standard" => InteractionMode::Standard,
                _ => InteractionMode::PhaseDriven,
            },
            heartbeat_after_ms: num(i, "heartbeatAfterMs"),
            heartbeat_interval_ms: num(i, "heartbeatIntervalMs"),
            escalation_policy: EscalationPolicy::HardBlockersOnly,
        });
        let staged = opt(r, "runResponses").map(|footers| {
            Rc::new(Staged {
                trace: trace.clone(),
                footers: footers.clone(),
                created: world.created.clone(),
            }) as Rc<dyn StagedRunResponses>
        });
        ProgressReporter::new(
            channel.clone(),
            manager.clone(),
            interaction,
            said(r, "language").map(|l| match l.as_str() {
                "tr" => ProgressLanguage::Tr,
                _ => ProgressLanguage::En,
            }),
            staged,
        )
    });

    if let Some(router) = &router {
        *reactions.router.borrow_mut() = Rc::downgrade(router);
    }
    if let Some(reporter) = &reporter {
        *reactions.reporter.borrow_mut() = Rc::downgrade(reporter);
    }

    let profile_db = db.open(":memory:").unwrap();
    let mut calls = Calls {
        router: router.clone(),
        channel: channel.clone(),
        dm_policy: Rc::new(DMPolicy::new()),
        profiles: Rc::new(UserProfileStore::new(db.clone(), profile_db.clone()).unwrap()),
        heartbeat: Rc::new(Heartbeat(trace.clone())),
        chat_work,
    };

    let mut steps: Vec<Value> = Vec::new();
    let mut counted = 0.0;
    for op in arr(&scenario, "ops") {
        trace.borrow_mut().clear();
        let name = str_of(op, "op");
        let m = manager.clone();
        let reason = said(op, "reason").and_then(|r| TaskCancelReason::parse(&r));
        let failed = |e: sb_tasks::Error| e.message();
        let t = || world.id(op, "t");
        let ticks = num(op, "ticks");
        if ticks > 0.0 {
            let (trace, log, from) = (trace.clone(), log.clone(), seen.get());
            sb_rt::start(async move {
                for i in 1..=ticks as u32 {
                    sb_rt::yield_now().await;
                    let lines = lines_after(&log, from);
                    push(
                        &trace,
                        vec!["tick".into(), number(f64::from(i)), number(lines)],
                    );
                }
            });
        }
        let result: Result<Option<Value>, String> = match name.as_str() {
            "submit" => {
                let o = opt(op, "options").cloned().unwrap_or(Value::Null);
                let options = SubmitOptions {
                    origin: said(&o, "origin").map(|v| TaskOrigin::parse(&v).unwrap()),
                    trigger_name: said(&o, "triggerName"),
                    workspace_policy: said(&o, "workspacePolicy")
                        .map(|_| TaskWorkspacePolicy::None),
                    supervisor_mode: said(&o, "supervisorMode")
                        .map(|v| SupervisorMode::parse(&v).unwrap()),
                    goal_tree: opt(&o, "goalTree").map(|g| tree(g, start)),
                    force_shared_planning: opt(&o, "forceSharedPlanning").and_then(Value::as_bool),
                    user_content: opt(&o, "userContent")
                        .and_then(Value::as_str)
                        .map(|c| UserContent::Text(c.clone())),
                    attachments: attachments(&o),
                    orchestrator: flag(&o, "orchestrator").then(|| Rc::new(NoOrchestrator) as _),
                    conversation_id: said(&o, "conversationId"),
                    user_id: said(&o, "userId"),
                    parent_id: opt(&o, "parentId").map(|_| world.id(&o, "parentId")),
                    goal_root_id: said(&o, "goalRootId"),
                    agent_id: said(&o, "agentId"),
                    campaign_id: said(&o, "campaignId"),
                };
                m.submit(
                    &said(op, "chat").unwrap_or_else(|| "c1".into()),
                    &said(op, "channel").unwrap_or_else(|| "web".into()),
                    &text(op, "prompt"),
                    options,
                )
                .map(|task| Some(summary(&task)))
                .map_err(failed)
            }
            "complete" => m
                .complete(&t(), &text(op, "text"))
                .map(|()| None)
                .map_err(failed),
            "fail" => m
                .fail(&t(), &text(op, "text"))
                .map(|()| None)
                .map_err(failed),
            "block" => m
                .block(&t(), &text(op, "text"))
                .map(|()| None)
                .map_err(failed),
            "notice" => m
                .append_task_notice(&t(), &text(op, "text"))
                .map(|()| None)
                .map_err(failed),
            "setAside" => m.set_aside_blocked(&t()).map(|()| None).map_err(failed),
            "announceOnce" => {
                let id = t();
                m.announce_blocked_once(&id, || {
                    for line in texts(op, "notices") {
                        m.append_task_notice(&id, &line)?;
                    }
                    if flag(op, "throws") {
                        return Err(sb_tasks::Error::Id("inside the hold".into()));
                    }
                    Ok::<_, sb_tasks::Error>(Some(Value::from("held")))
                })
                .map_err(failed)
            }
            "status" => m
                .update_status(&t(), TaskStatus::parse(&str_of(op, "status")).unwrap())
                .map(|()| None)
                .map_err(failed),
            "verification" => {
                let verdict = opt(op, "verdict").unwrap();
                m.set_verification(
                    &t(),
                    &TaskTestVerdict {
                        tests_green: opt(verdict, "testsGreen").and_then(Value::as_bool),
                        detail: text(verdict, "detail"),
                        unfiltered: opt(verdict, "unfiltered").and_then(Value::as_bool),
                        ..TaskTestVerdict::default()
                    },
                );
                Ok(None)
            }
            "progress" => m
                .add_progress(&t(), &progress_update(op.get("message").unwrap()))
                .map(|()| None)
                .map_err(failed),
            "sink" => {
                let sink = executor.sinks.borrow().get(&t()).cloned();
                sink.map_or(Ok(()), |sink| {
                    sink(progress_update(op.get("message").unwrap()))
                })
                .map(|()| None)
                .map_err(|error| error.message)
            }
            "touch" => m.touch(&t()).map(|()| None).map_err(failed),
            "attachGoalRoot" => m
                .attach_goal_root(&t(), &str_of(op, "goal"))
                .map(|()| None)
                .map_err(failed),
            "cancel" => m
                .cancel(&t(), reason)
                .map(|v| Some(v.into()))
                .map_err(failed),
            "cancelGoal" => m
                .cancel_goal_root(&str_of(op, "goal"), reason)
                .map(|v| Some(v.into()))
                .map_err(failed),
            "pause" => m.pause_task(&t()).map(|v| Some(v.into())).map_err(failed),
            "resume" => m
                .resume_task(&t())
                .map(|v| Some(maybe_summary(v)))
                .map_err(failed),
            "retry" => m
                .retry_task(&t())
                .map(|v| Some(maybe_summary(v)))
                .map_err(failed),
            "retryGoal" => m
                .retry_goal_root(&str_of(op, "goal"), said(op, "node").as_deref())
                .map(|v| Some(maybe_summary(v)))
                .map_err(failed),
            "replan" => m
                .replan_goal_root(&str_of(op, "goal"), &texts(op, "reasons"))
                .map(|v| Some(maybe_summary(v)))
                .map_err(failed),
            "resumeGoal" => m
                .resume_goal_root(&str_of(op, "goal"))
                .map(|v| Some(maybe_summary(v)))
                .map_err(failed),
            "recover" => m.recover_on_startup().map(|()| None).map_err(failed),
            "shutdown" => m
                .fail_active_tasks_on_shutdown(opt(op, "reason").and_then(Value::as_str))
                .map(|()| None)
                .map_err(failed),
            "restart" => {
                manager = world.manager();
                Ok(None)
            }
            "enqueueThrows" => {
                executor
                    .throws
                    .set(opt(op, "times").and_then(Value::as_number).unwrap_or(1.0) as u32);
                Ok(None)
            }
            "goalTree" => {
                goals
                    .as_ref()
                    .unwrap()
                    .upsert_tree(&tree(op, start), said(op, "status").as_deref())
                    .unwrap();
                Ok(None)
            }
            "checkpoint" => {
                let checkpoint = Checkpoint::new(
                    t().as_str(),
                    said(op, "chat").unwrap_or_else(|| "c1".into()).as_str(),
                    sb_rt::date_now(),
                    CheckpointStage::BudgetExceeded,
                    "m",
                    texts(op, "touchedFiles"),
                );
                sb_rt::start(checkpoints.save(&checkpoint)).await.unwrap();
                Ok(None)
            }
            "age" => {
                let ms = num(op, "days") * 86_400_000.0;
                let id = t();
                execute(
                    &db,
                    &tasks_path,
                    format!(
                        "UPDATE tasks SET created_at = created_at - {ms}, updated_at = updated_at - {ms}, \
                         completed_at = completed_at - {ms} WHERE id = '{id}'"
                    ),
                );
                Ok(None)
            }
            // The recorder writes the database a later scenario starts from.
            "snapshot" => Ok(None),
            "get" => m
                .get_status(&t())
                .map(|v| Some(maybe_summary(v)))
                .map_err(failed),
            "latest" => m
                .find_latest_lineage_task(&t())
                .map(|v| Some(maybe_summary(v)))
                .map_err(failed),
            "inLineage" => m
                .is_in_lineage(&world.id(op, "root"), &t())
                .map(|v| Some(v.into()))
                .map_err(failed),
            "rootId" => m
                .find_lineage_root_id(&t())
                .map(|v| Some(v.map_or(Value::Null, |id| id.as_str().into())))
                .map_err(failed),
            "deliberateStop" => m
                .lineage_has_deliberate_stop(&t())
                .map(|v| Some(v.into()))
                .map_err(failed),
            "liveInLineage" => Ok(Some(summaries(&m.list_live_in_lineage(&t())))),
            "latestUserChat" => m
                .find_latest_user_chat()
                .map(|v| {
                    Some(v.map_or(Value::Null, |chat| {
                        obj(vec![
                            ("chatId", chat.chat_id.as_str().into()),
                            ("channelType", chat.channel_type.as_str().into()),
                        ])
                    }))
                })
                .map_err(failed),
            "priorProgress" => Ok(Some(m.prior_progress_summary(&t()).into())),
            "list" => m
                .list_tasks(
                    &said(op, "chat").unwrap_or_else(|| "c1".into()),
                    opt(op, "limit").and_then(Value::as_number),
                )
                .map(|v| Some(summaries(&v)))
                .map_err(failed),
            "stuck" => m
                .list_stuck_executing(num(op, "ms"))
                .map(|v| Some(summaries(&v)))
                .map_err(failed),
            "active" => m
                .list_active_tasks(&said(op, "chat").unwrap_or_else(|| "c1".into()))
                .map(|v| Some(summaries(&v)))
                .map_err(failed),
            "allActive" => m
                .list_all_active_tasks()
                .map(|v| Some(summaries(&v)))
                .map_err(failed),
            "pausedByRestart" => m
                .list_paused_by_restart(opt(op, "limit").and_then(Value::as_number))
                .map(|v| Some(summaries(&v)))
                .map_err(failed),
            "recoverable" => m
                .list_recoverable_tasks(opt(op, "limit").and_then(Value::as_number))
                .map(|v| Some(summaries(&v)))
                .map_err(failed),
            "foreground" => {
                let excluded = names(op, "excluded");
                let count = m.count_active_foreground_tasks(&excluded).unwrap();
                let any = m.has_active_foreground_tasks(&excluded).unwrap();
                Ok(Some(Value::from(vec![number(count as f64), any.into()])))
            }
            "continuation" => {
                let from = opt(op, "from").unwrap();
                let (channel_type, chat_id) = (str_of(from, "channelType"), str_of(from, "chatId"));
                let (user, conversation) = (said(from, "userId"), said(from, "conversationId"));
                continuation_for(
                    &m,
                    ReplyFrom {
                        channel_type: &channel_type,
                        chat_id: &chat_id,
                        user_id: user.as_deref(),
                        conversation_id: conversation.as_deref(),
                    },
                    &text(op, "reply"),
                )
                .map(|found| {
                    Some(found.map_or(Value::Null, |c| {
                        obj(vec![
                            ("parentId", c.parent_id.as_str().into()),
                            ("prompt", c.prompt.into()),
                        ])
                    }))
                })
                .map_err(failed)
            }
            "staleWake" => {
                let tip = opt(op, "tip").and_then(|_| {
                    m.get_status(&world.id(op, "tip"))
                        .unwrap()
                        .map(|task| Row::from(&task))
                });
                let said = stale_wake_reason(Some(&*m), &t(), tip.as_ref());
                Ok(Some(said.map_or(Value::Null, |s| s.as_str().into())))
            }
            "lineageCancelled" => {
                let row = m.get_status(&t()).unwrap().map(|task| Row::from(&task));
                Ok(Some(row.map_or(Value::Null, |row| {
                    lineage_cancelled(Some(&*m), &row, || {
                        let tip = m
                            .find_latest_lineage_task(&row.id)
                            .map_err(sb_tasks::Error::into_app)?;
                        Ok(tip.map(|task| Row::from(&task)))
                    })
                    .into()
                })))
            }
            "say" | "autonomous" | "bench" => sb_rt::start(calls.begin(op, m)).await,
            "together" => {
                for (i, inner) in arr(op, "ops").iter().enumerate() {
                    let (work, trace) = (calls.begin(inner, m.clone()), trace.clone());
                    sb_rt::start(async move {
                        let (how, what) = match sb_rt::start(work).await {
                            Ok(value) => ("settled", value.unwrap_or(Value::Null)),
                            Err(message) => ("rejected", message.as_str().into()),
                        };
                        push(&trace, vec![how.into(), number(i as f64), what]);
                    });
                }
                Ok(None)
            }
            "pace" => {
                let set = opt(op, "set").unwrap();
                for (key, cell) in [("ticks", &channel.ticks), ("ms", &channel.ms)] {
                    if let Some(v) = opt(set, key).and_then(Value::as_number) {
                        cell.set(v);
                    }
                }
                Ok(None)
            }
            "drop" => {
                router = None;
                calls.router = None;
                Ok(None)
            }
            "closeTasks" => {
                storage.close().unwrap();
                Ok(None)
            }
            "sql" => {
                let mut sql = str_of(op, "sql");
                for n in 0..10 {
                    let mark = format!("${n}");
                    if sql.contains(&mark) {
                        let id = world
                            .created
                            .borrow()
                            .get(n)
                            .cloned()
                            .unwrap_or_else(|| "task_missing".to_owned());
                        sql = sql.replace(&mark, &id);
                    }
                }
                match said(op, "db").as_deref() {
                    Some("profiles") => db
                        .with(&profile_db, move |c| sb_sqlite::exec(c, &sql))
                        .unwrap(),
                    other => {
                        let file = format!("{}.db", other.unwrap_or("tasks"));
                        execute(&db, &path(&file), sql);
                    }
                }
                Ok(None)
            }
            "command" => {
                let set = opt(op, "set").unwrap();
                for (key, cell) in [
                    ("handled", &handler.handled),
                    ("throws", &handler.throws),
                    ("handleThrows", &handler.handle_throws),
                ] {
                    if let Some(v) = opt(set, key).and_then(Value::as_bool) {
                        cell.set(v);
                    }
                }
                Ok(None)
            }
            "campaign" => {
                let set = opt(op, "set").unwrap();
                for (key, cell) in [
                    ("handled", &campaign.handled),
                    ("throws", &campaign.throws),
                    ("followThrows", &campaign.follow_throws),
                ] {
                    if let Some(v) = opt(set, key).and_then(Value::as_bool) {
                        cell.set(v);
                    }
                }
                Ok(None)
            }
            "channelFail" => {
                *channel.failing.borrow_mut() = names(op, "methods").into_iter().collect();
                Ok(None)
            }
            "advance" => {
                advance(num(op, "ms")).await;
                Ok(None)
            }
            "dispose" => {
                if str_of(op, "what") == "router" {
                    router.as_ref().unwrap().dispose();
                } else {
                    reporter.as_ref().unwrap().dispose();
                }
                Ok(None)
            }
            "trust" => {
                let kind = TrustKind::parse(&str_of(op, "kind")).unwrap();
                chat.r#use(Some(&t()), &str_of(op, "project"), "ann", kind, true, &[])
                    .unwrap();
                Ok(None)
            }
            other => panic!("unknown op {other}"),
        };
        let quiet = !matches!(result, Ok(Some(_)));
        outcome(result, &trace);
        if quiet && ticks > 0.0 {
            push(&trace, vec!["done".into()]);
        }
        advance(1.0).await;
        let total = metrics.get_snapshot(None).total_messages;
        if total > counted {
            push(&trace, vec!["recorded".into(), number(total - counted)]);
            counted = total;
        }
        let entry = obj(vec![
            ("op", name.as_str().into()),
            ("trace", trace.borrow().clone().into()),
            ("logs", new_logs(&log, &seen)),
        ]);
        steps.push(entry);
    }

    let mut saved = rows(&db, &tasks_path, "SELECT * FROM tasks ORDER BY rowid");
    for row in &mut saved {
        if let Value::Object(object) = row
            && !matches!(object.get("attachments"), None | Some(Value::Null))
        {
            object.insert("attachments", "present");
        }
    }
    let progress = rows(
        &db,
        &tasks_path,
        "SELECT task_id, message, timestamp FROM task_progress ORDER BY id",
    );
    let trees = if goals.is_some() {
        rows(
            &db,
            &path("goals.db"),
            "SELECT root_id, status FROM goal_trees ORDER BY rowid",
        )
    } else {
        Vec::new()
    };
    let kept = rows(
        &db,
        &path("checkpoints.db"),
        "SELECT * FROM task_checkpoints ORDER BY rowid",
    );
    if let Some(router) = &router {
        router.dispose();
    }
    if let Some(reporter) = &reporter {
        reporter.dispose();
    }
    storage.close().unwrap();
    normalize(
        obj(vec![
            ("steps", steps.into()),
            ("tasks", saved.into()),
            ("progress", progress.into()),
            ("goals", trees.into()),
            ("checkpoints", kept.into()),
        ]),
        start,
    )
}
