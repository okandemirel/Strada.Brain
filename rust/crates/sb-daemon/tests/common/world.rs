//! The collaborators of a heartbeat loop, as the recording scripts stand them in.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_budget::daemon::budget::budget_tracker::{TrackerEntry, TrackerStorage};
use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::traits::{TaskControl, TaskControlSubmitOptions, TaskListener};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value};
use sb_records::daemon::daemon_storage::{BudgetEntryInsert, DaemonStorage};
use sb_replay::{number, object};
use sb_rt::Emit;

pub fn text(s: impl AsRef<str>) -> Value {
    Value::String(s.as_ref().into())
}

/// Sets `key` only when there is something, as `JSON.stringify` drops an absent member.
fn optional(into: &mut Object, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        into.insert(key, value);
    }
}

fn record<const N: usize>(properties: [(&str, Option<Value>); N]) -> Value {
    let mut out = Object::new();
    for (key, value) in properties {
        optional(&mut out, key, value);
    }
    Value::Object(out)
}

/// A daemon event as the original's bus is handed it.
pub fn event(event: &DaemonEvent) -> Value {
    use DaemonEvent as E;
    let some = |v: Value| Some(v);
    let num = |n: f64| Some(number(n));
    let str = |s: &str| Some(text(s));
    let payload = match event {
        E::DaemonTick(e) => record([
            ("timestamp", num(e.timestamp)),
            ("triggerCount", num(e.trigger_count)),
        ]),
        E::DaemonTriggerFired(e) => record([
            ("triggerName", str(&e.trigger_name)),
            ("taskId", e.task_id.as_deref().map(text)),
            ("timestamp", num(e.timestamp)),
        ]),
        E::DaemonTriggerFailed(e) => record([
            ("triggerName", str(&e.trigger_name)),
            ("error", some(Value::String(e.error.clone()))),
            ("circuitState", str(e.circuit_state.as_str())),
            ("timestamp", num(e.timestamp)),
        ]),
        E::DaemonBudgetWarning(e) => record([
            ("usedUsd", num(e.used_usd)),
            ("limitUsd", num(e.limit_usd)),
            ("pct", num(e.pct)),
            ("timestamp", num(e.timestamp)),
        ]),
        E::DaemonBudgetExceeded(e) => record([
            ("source", e.source.as_deref().map(text)),
            ("usedUsd", num(e.used_usd)),
            ("limitUsd", num(e.limit_usd)),
            ("timestamp", num(e.timestamp)),
        ]),
        E::DaemonApprovalRequested(e) => record([
            ("approvalId", str(&e.approval_id)),
            ("toolName", str(&e.tool_name)),
            ("triggerName", e.trigger_name.as_deref().map(text)),
            ("urgency", e.urgency.map(|u| text(u.as_str()))),
            ("timestamp", num(e.timestamp)),
        ]),
        E::DaemonApprovalDecided(e) => record([
            ("approvalId", str(&e.approval_id)),
            ("decision", str(e.decision.as_str())),
            ("decidedBy", e.decided_by.as_deref().map(text)),
            ("timestamp", num(e.timestamp)),
        ]),
        E::DaemonFileChange(e) => record([
            ("triggerName", str(&e.trigger_name)),
            (
                "paths",
                some(Value::Array(e.paths.iter().map(text).collect())),
            ),
            (
                "eventTypes",
                some(Value::Array(e.event_types.iter().map(text).collect())),
            ),
            ("timestamp", num(e.timestamp)),
        ]),
        E::DaemonChecklistDue(e) => record([
            ("triggerName", str(&e.trigger_name)),
            (
                "items",
                some(Value::Array(
                    e.items
                        .iter()
                        .map(|item| {
                            record([
                                ("text", some(Value::String(item.text.clone()))),
                                ("priority", str(&item.priority)),
                                ("checked", some(item.checked.into())),
                                ("schedule", item.schedule.as_deref().map(text)),
                                (
                                    "multilineDescription",
                                    item.multiline_description.clone().map(Value::String),
                                ),
                            ])
                        })
                        .collect(),
                )),
            ),
            ("timestamp", num(e.timestamp)),
        ]),
        E::DaemonWebhookReceived(e) => record([
            ("triggerName", str(&e.trigger_name)),
            ("action", some(Value::String(e.action.clone()))),
            ("source", e.source.clone().map(Value::String)),
            ("timestamp", num(e.timestamp)),
        ]),
        E::DaemonTriggerDeduplicated(e) => record([
            ("triggerName", str(&e.trigger_name)),
            ("reason", str(e.reason.as_str())),
            ("timestamp", num(e.timestamp)),
        ]),
        E::DaemonMaintenance(e) => record([
            ("type", str(&e.r#type)),
            ("count", num(e.count)),
            ("timestamp", num(e.timestamp)),
        ]),
        other => panic!("the daemon core does not emit {other:?}"),
    };
    object([
        ("name", text(sb_rt::Event::name(event))),
        ("payload", payload),
    ])
}

/// What a step saw: the events and the submits (the log lines are read from the log file).
#[derive(Default)]
pub struct Trace {
    pub events: RefCell<Vec<Value>>,
    pub submits: RefCell<Vec<Value>>,
}

pub struct Bus(pub Rc<Trace>);

impl Emit<DaemonEvent> for Bus {
    fn emit(&self, event_emitted: &DaemonEvent) {
        self.0.events.borrow_mut().push(event(event_emitted));
    }
}

pub struct Tasks {
    pub trace: Rc<Trace>,
    pub known: RefCell<Vec<Task>>,
    pub listeners: RefCell<Vec<(&'static str, TaskListener)>>,
    pub submit_mode: RefCell<String>,
    pub foreground: Cell<bool>,
    made: Cell<u32>,
}

impl Tasks {
    pub fn new(trace: Rc<Trace>) -> Self {
        Tasks {
            trace,
            known: RefCell::default(),
            listeners: RefCell::default(),
            submit_mode: RefCell::new("ok".to_owned()),
            foreground: Cell::new(false),
            made: Cell::new(0),
        }
    }

    pub fn last(&self) -> String {
        format!("task_{}", self.made.get())
    }
    pub fn add(&self, id: &str, origin: Option<&str>) {
        self.known.borrow_mut().retain(|t| t.id != id);
        self.known.borrow_mut().push(task(
            id.to_owned(),
            TaskStatus::Completed,
            origin.map(|o| {
                if o == "daemon" {
                    TaskOrigin::Daemon
                } else {
                    TaskOrigin::User
                }
            }),
        ));
    }
    pub fn settle2(&self, id: &str, event_name: &str) -> Option<String> {
        if let Some(task) = self.known.borrow_mut().iter_mut().find(|t| *t.id == *id) {
            task.status = match event_name {
                "completed" => TaskStatus::Completed,
                "failed" => TaskStatus::Failed,
                _ => TaskStatus::Cancelled,
            };
        }
        let wanted = format!("task:{event_name}");
        let l: Vec<TaskListener> = self
            .listeners
            .borrow()
            .iter()
            .filter(|(e, _)| *e == wanted)
            .map(|(_, l)| Rc::clone(l))
            .collect();
        for l in l {
            if let Err(e) = l(id) {
                return Some(e.message);
            }
        }
        None
    }

    pub fn settle(&self, id: &str, event_name: &str) {
        if let Some(task) = self.known.borrow_mut().iter_mut().find(|t| *t.id == *id) {
            task.status = match event_name {
                "completed" => TaskStatus::Completed,
                "failed" => TaskStatus::Failed,
                _ => TaskStatus::Cancelled,
            };
        }
        let wanted = format!("task:{event_name}");
        let listeners: Vec<TaskListener> = self
            .listeners
            .borrow()
            .iter()
            .filter(|(e, _)| *e == wanted)
            .map(|(_, l)| Rc::clone(l))
            .collect();
        for listener in listeners {
            listener(id).unwrap();
        }
    }
}

pub fn task(id: String, status: TaskStatus, origin: Option<TaskOrigin>) -> Task {
    Task {
        estimated_cost_usd: None,
        id,
        chat_id: "daemon".to_owned(),
        channel_type: "daemon".to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
        title: "task".into(),
        status,
        prompt: "".into(),
        result: None,
        verification: None,
        error: None,
        progress: Vec::new(),
        created_at: 0.0,
        updated_at: 0.0,
        cancel_reason: None,
        completed_at: None,
        parent_id: None,
        origin,
        trigger_name: None,
        workspace_policy: None,
        supervisor_mode: None,
        goal_tree: None,
        force_shared_planning: None,
        user_content: None,
        attachments: None,
        orchestrator: None,
    }
}

impl TaskControl for Tasks {
    fn submit(
        &self,
        chat_id: String,
        channel_type: String,
        prompt: String,
        options: Option<TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        let options = options.unwrap();
        self.trace.submits.borrow_mut().push(record([
            ("chatId", Some(text(chat_id))),
            ("channelType", Some(text(channel_type))),
            ("prompt", Some(text(prompt))),
            ("origin", options.origin.map(|o| text(o.as_str()))),
            ("triggerName", options.trigger_name.as_deref().map(text)),
        ]));
        let mode = self.submit_mode.borrow().clone();
        if mode == "throw" {
            return Err(AppError::new("the queue is closed"));
        }
        self.made.set(self.made.get() + 1);
        let status = if mode == "failed" {
            TaskStatus::Failed
        } else {
            TaskStatus::Pending
        };
        let made = task(format!("task_{}", self.made.get()), status, options.origin);
        self.known.borrow_mut().push(made.clone());
        Ok(made)
    }

    fn get_status(&self, id: String) -> Result<Option<Task>, AppError> {
        Ok(self.known.borrow().iter().find(|t| *t.id == *id).cloned())
    }

    fn list_active_tasks(&self, _chat_id: String) -> Result<Vec<Task>, AppError> {
        unreachable!("the loop does not list tasks")
    }

    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        unreachable!("the loop does not list tasks")
    }

    fn fail(&self, _task_id: String, _error: String) -> Result<(), AppError> {
        unreachable!("the loop fails no task")
    }

    fn has_active_foreground_tasks(&self) -> Result<bool, AppError> {
        Ok(self.foreground.get())
    }

    fn on(&self, event_name: &'static str, listener: TaskListener) {
        self.listeners.borrow_mut().push((event_name, listener));
    }

    fn off(&self, event_name: &'static str, listener: &TaskListener) {
        self.listeners
            .borrow_mut()
            .retain(|(e, l)| *e != event_name || !Rc::ptr_eq(l, listener));
    }
}

/// What the budget tracker takes from the daemon's storage.
pub struct Ledger(pub Rc<DaemonStorage>);

fn storage_error(error: impl std::fmt::Display) -> AppError {
    AppError::new(error.to_string())
}

impl TrackerStorage for Ledger {
    fn insert_budget_entry(&self, entry: TrackerEntry) -> Result<(), AppError> {
        self.0
            .insert_budget_entry(&BudgetEntryInsert {
                cost_usd: entry.cost_usd,
                model: entry.model,
                tokens_in: entry.tokens_in,
                tokens_out: entry.tokens_out,
                trigger_name: entry.trigger_name,
                timestamp: entry.timestamp,
            })
            .map_err(storage_error)
    }

    fn sum_budget_since(&self, since_ms: f64) -> Result<f64, AppError> {
        self.0.sum_budget_since(since_ms).map_err(storage_error)
    }

    fn sum_budget_for_source(&self, source: &str, window_start: f64) -> Result<f64, AppError> {
        self.0
            .sum_budget_for_source(source, window_start)
            .map_err(storage_error)
    }

    fn set_daemon_state(&self, key: &str, value: &str) -> Result<(), AppError> {
        self.0.set_daemon_state(key, value).map_err(storage_error)
    }

    fn get_daemon_state(&self, key: &str) -> Result<Option<String>, AppError> {
        self.0.get_daemon_state(key).map_err(storage_error)
    }
}

/// Holds every clock of this thread at `at`. The runtime's can only go forward.
pub fn set_clock(at: f64) {
    sb_records::host::test_hooks::set_now(Some(at));
    let behind = at - sb_rt::date_now();
    assert!(behind >= 0.0, "the clock of a script only goes forward");
    sb_rt::pass_virtual_time(behind as u64);
}

/// Lets what is queued run.
pub async fn flush() {
    for _ in 0..20 {
        sb_rt::yield_now().await;
    }
}

pub type Unit = LocalFuture<'static, Result<(), AppError>>;
