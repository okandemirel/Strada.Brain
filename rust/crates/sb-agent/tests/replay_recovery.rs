//! `fixtures/sb-agent/W8-AG1/recovery.ts`.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use common::*;
use sb_agent::agents::orchestrator::{
    CheckpointParams, Orchestrator, Resubmission, is_install_consent,
};
use sb_budget::budget::budget_config_store::BudgetConfigStorage;
use sb_budget::budget::events::{BudgetEvent, BudgetEventBus};
use sb_budget::budget::ledger::{BudgetEntry, BudgetStorage, DailyHistoryRow, StorageCapabilities};
use sb_budget::budget::owner::{BudgetProcessOptions, OwnerRow};
use sb_budget::budget::reservations::ReservationRow;
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_contracts::AppError;
use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::traits::TaskControl;
use sb_goals::tasks::checkpoint_replay::{ReplayStart, note_replayed_run};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_memory::memory::unified::user_profile_store::UserProfileStore;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_records::checkpoint_store::{Checkpoint, TaskCheckpointStore};
use sb_replay::{Outcome, TempDir};
use sb_rt::{Hooks, Task as Waiting, use_virtual_time};
use sb_security::security::dm_policy::DMPolicy;
use sb_sqlite::Db;
use sb_values::common::setup_contract::{
    PostSetupBootstrap, PostSetupBootstrapAutonomy, PostSetupBootstrapContext,
};

type Trace = Rc<RefCell<Vec<Value>>>;

fn array(items: Vec<Value>) -> Value {
    Value::Array(items)
}

fn undefined() -> Value {
    obj(vec![("$js", s("undefined"))])
}

struct World {
    db: Db,
    dir: TempDir,
}

impl World {
    fn new() -> Self {
        Self {
            db: Db::spawn().unwrap(),
            dir: TempDir::new().unwrap(),
        }
    }

    fn path(&self) -> String {
        format!("{}/checkpoints.db", self.dir.path())
    }

    fn store(&self) -> TaskCheckpointStore {
        let mut store = TaskCheckpointStore::new(self.db.clone(), self.path())
            .with_strada_home(format!("{}/home", self.dir.path()));
        store.initialize().unwrap();
        store
    }

    fn rows(&self) -> Value {
        let handle = self.db.open(&self.path()).unwrap();
        let rows = self
            .db
            .with(&handle, |c| {
                sb_sqlite::all(c, "SELECT * FROM task_checkpoints ORDER BY task_id", &[])
            })
            .unwrap();
        array(rows.into_iter().map(pinned_row).collect())
    }
}

/// The script's clock stands still here.
const NOW: f64 = 1_800_000_000_000.0;
/// The timestamps the script itself writes into its rows.
const WRITTEN: [f64; 2] = [1_799_000_000_000.0, 1_799_100_000_000.0];

/// A row with the time of this run put back to the script's. The run's clock stands still from
/// its start, so a stamp is that moment exactly; the run's own save is 5 ms after it.
fn pinned_row(mut row: Object) -> Value {
    let stamped = row.get("timestamp").and_then(Value::as_number).unwrap();
    if !WRITTEN.contains(&stamped) {
        let payload = row.get("payload").and_then(Value::as_str).cloned().unwrap();
        let payload = payload.to_string_lossy();
        let after = stamped - sb_rt::date_now();
        let own = if payload.contains("saved by the run") {
            5.0
        } else {
            0.0
        };
        assert_eq!(after, own, "when the row was stamped");
        let pinned = NOW + after;
        let payload = payload.replace(
            &format!("\"timestamp\":{stamped}"),
            &format!("\"timestamp\":{pinned}"),
        );
        row.insert("timestamp", Value::from(pinned));
        row.insert("payload", s(&payload));
    }
    Value::Object(row)
}

fn warnings(prefixes: &[&str]) -> Value {
    let all = logs();
    array(
        all.as_array()
            .unwrap()
            .iter()
            .filter(|line| {
                let line = line.as_str().unwrap().to_string_lossy();
                prefixes.iter().any(|p| line.starts_with(p))
            })
            .cloned()
            .collect(),
    )
}

fn number_of(v: &Value) -> f64 {
    sb_replay::to_number(v)
}

fn params_of(p: &Value) -> CheckpointParams {
    let string = |key| p.get(key).and_then(Value::as_str).cloned();
    CheckpointParams {
        task_id: text(p, "taskId").unwrap(),
        chat_id: text(p, "chatId").unwrap(),
        user_id: text(p, "userId"),
        channel_type: text(p, "channelType"),
        conversation_id: text(p, "conversationId"),
        last_user_message: string("lastUserMessage").unwrap(),
        touched_files: list(p, "touchedFiles")
            .iter()
            .map(|f| f.as_str().cloned().unwrap())
            .collect(),
    }
}

async fn writers(input: Value) -> Value {
    let world = World::new();
    let store = Rc::new(world.store());
    let o = plain();
    let writes = list(&input, "writes");
    let rolling = |i: usize| params_of(writes[i].get("p").unwrap());
    // No store yet: nothing is written.
    o.clone()
        .save_rolling_checkpoint_for_tests(rolling(4))
        .await
        .unwrap();
    o.set_task_checkpoint_store(store.clone());
    mark();
    for write in writes {
        let p = write.get("p").unwrap();
        if text(write, "op").unwrap() == "budget" {
            let used = number_of(p.get("used").unwrap());
            let budget = number_of(p.get("budget").unwrap());
            o.clone()
                .save_budget_exceeded_checkpoint_for_tests(params_of(p), used, budget)
                .await
                .unwrap();
        } else {
            o.clone()
                .save_rolling_checkpoint_for_tests(params_of(p))
                .await
                .unwrap();
        }
    }
    let written = world.rows();
    // The script closes the store; one that was never opened refuses the same way.
    o.set_task_checkpoint_store(Rc::new(TaskCheckpointStore::new(
        world.db.clone(),
        world.path(),
    )));
    o.clone()
        .save_rolling_checkpoint_for_tests(rolling(4))
        .await
        .unwrap();
    obj(vec![("rows", written), ("logs", warnings(&["warn"]))])
}

/// A message without its time.
fn message_value(m: &IncomingMessage) -> Value {
    let entries = vec![
        ("channelType", s(m.channel_type.as_str())),
        ("chatId", s(&m.chat_id)),
        (
            "conversationId",
            m.conversation_id.as_deref().map_or_else(undefined, s),
        ),
        ("userId", s(&m.user_id)),
        ("text", Value::String(m.text.clone())),
    ];
    obj(entries)
}

async fn resume(input: Value) -> Value {
    let world = World::new();
    let store = Rc::new(world.store());
    for row in list(&input, "saved") {
        let object = row.as_object().unwrap().clone();
        store.save(&Checkpoint::from_object(object)).await.unwrap();
    }
    let sent = Rc::<Sent>::default();
    let handled = Trace::default();
    let gate = Rc::new(Cell::new(false));
    let mut opts = options(
        Rc::new(Providers(Scripted::silent())),
        Vec::new(),
        sent.clone(),
        "/project",
    );
    if truthy(&input, "sendFails") {
        opts.channel = Rc::new(Gone);
    }
    let (messages, held, spec, saver) =
        (handled.clone(), gate.clone(), input.clone(), store.clone());
    opts.test_hooks.handle_message = Some(Rc::new(move |message| {
        messages.borrow_mut().push(message_value(&message));
        let (held, spec, saver) = (held.clone(), spec.clone(), saver.clone());
        Box::pin(async move {
            if truthy(&spec, "twice") {
                while !held.get() {
                    sb_rt::yield_now().await;
                }
            }
            match text(&spec, "handle").as_deref() {
                Some("complete") => note_replayed_run(true),
                Some(how) => {
                    if how == "throw and save" {
                        let mut object = Object::new();
                        object.insert("taskId", "task-9");
                        object.insert("chatId", "chat-1");
                        object.insert("timestamp", sb_rt::date_now() + 5.0);
                        object.insert("stage", "budget_exceeded");
                        object.insert("lastUserMessage", "saved by the run");
                        object.insert("touchedFiles", vec![JsString::from("a.cs")]);
                        saver.save(&Checkpoint::from_object(object)).await.unwrap();
                    }
                    return Err(AppError::new("the run broke"));
                }
                None => {}
            }
            Ok(())
        })
    }));
    let o = Orchestrator::new(opts).unwrap();
    if !truthy(&input, "noStore") {
        o.set_task_checkpoint_store(store.clone());
    }
    if let Some(routing) = input.get("routing") {
        o.remember_routing(
            "chat-1",
            &IncomingMessage {
                channel_type: ChannelType::from(text(routing, "channelType").unwrap().as_str()),
                chat_id: "chat-1".to_owned(),
                conversation_id: text(routing, "conversationId"),
                monitor_scope: None,
                user_id: text(routing, "userId").unwrap(),
                text: JsString::new(),
                attachments: None,
                reply_to: None,
                reply_token: None,
                timestamp: 0.0,
            },
        );
    }
    if let Some(budget) = input.get("budget").and_then(Value::as_number) {
        o.set_unified_budget_manager(budget_of(budget));
    }
    mark();
    let task_id = text(&input, "taskId");
    let user_id = text(&input, "userId");
    let run = || {
        o.clone()
            .continue_from_checkpoint("chat-1".to_owned(), task_id.clone(), user_id.clone())
    };
    let first = run().await;
    let second = if truthy(&input, "twice") {
        Some(replay_value(&run().await))
    } else {
        None
    };
    gate.set(true);
    let first_value = replay_value(&first);
    let carried = carried_of(first).await;
    let third = if truthy(&input, "twice") {
        let third = run().await;
        let value = replay_value(&third);
        carried_of(third).await;
        Some(value)
    } else {
        None
    };
    let left = world.rows();
    let handled = handled.borrow().clone();
    let sent = sent.0.borrow().clone();
    obj(vec![
        ("first", first_value),
        ("second", second.unwrap_or(Value::Null)),
        ("third", third.unwrap_or(Value::Null)),
        ("carried", carried),
        ("handled", array(handled)),
        ("sent", array(sent)),
        ("rows", left),
        ("logs", warnings(&["warn", "error"])),
    ])
}

async fn retry(input: Value, trace: Trace, done: Waiting<()>) -> Value {
    let mut opts = options(
        Rc::new(Providers(Scripted::silent())),
        Vec::new(),
        Rc::default(),
        "/project",
    );
    let calls = trace.clone();
    let (ran, rejects) = (done.clone(), truthy(&input, "handleRejects"));
    opts.test_hooks.handle_message = Some(Rc::new(move |message| {
        calls
            .borrow_mut()
            .push(array(vec![s("handle"), message_value(&message)]));
        let out = if rejects {
            Err(AppError::new("the run broke"))
        } else {
            ran.settle(());
            Ok(())
        };
        Box::pin(std::future::ready(out))
    }));
    let o = Orchestrator::new(opts).unwrap();
    if !truthy(&input, "noManager") {
        o.set_task_manager(Rc::new(Tasks {
            spec: input.clone(),
            trace: trace.clone(),
        }));
    }
    let user = text(&input, "userId");
    let waited = done.clone();
    let result = o.resubmit_blocked_task("task-1", user.as_deref());
    let (status, reason) = match result {
        Resubmission::Submitted => {
            waited.await;
            ("submitted", Value::Null)
        }
        Resubmission::NotFound { reason } => ("not_found", s(&reason)),
        Resubmission::Error { reason } => ("error", s(&reason)),
    };
    let calls = trace.borrow().clone();
    obj(vec![
        (
            "result",
            obj(vec![("status", s(status)), ("reason", reason)]),
        ),
        ("calls", array(calls)),
    ])
}

fn terminal(input: Value) -> Value {
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    for failure in list(&input, "failures") {
        health.record_failure("mock", &failure.as_str().unwrap().to_string_lossy());
    }
    let mut opts = options(
        Rc::new(Providers(Scripted::silent())),
        Vec::new(),
        Rc::default(),
        "/project",
    );
    opts.provider_health = health;
    let o = Orchestrator::new(opts).unwrap();
    let statuses = [
        None,
        Some(TerminalStatus::Completed),
        Some(TerminalStatus::Failed),
        Some(TerminalStatus::Blocked),
    ];
    let mut out = Vec::new();
    for reason in list(&input, "reasons") {
        let reason = reason.as_str().map(JsString::to_string_lossy);
        for status in statuses {
            let key = o.terminal_message_for_tests(reason.as_deref(), status);
            out.push(key.map_or(Value::Null, |k| s(k.as_str())));
        }
    }
    array(out)
}

async fn bootstrap(input: Value) -> Value {
    let db = Db::spawn().unwrap();
    let handle = db.open(":memory:").unwrap();
    let profiles = Rc::new(UserProfileStore::new(db, handle).unwrap());
    let policy = Rc::new(DMPolicy::new());
    let sent = Rc::<Sent>::default();
    let mut opts = options(
        Rc::new(Providers(Scripted::silent())),
        Vec::new(),
        sent.clone(),
        "/project",
    );
    opts.user_profile_store = Some(profiles.clone());
    opts.dm_policy = Some(policy.clone());
    let o = Orchestrator::new(opts).unwrap();
    let request = PostSetupBootstrap {
        language: text(&input, "language").unwrap(),
        autonomy: input.get("autonomy").map(|a| PostSetupBootstrapAutonomy {
            enabled: truthy(a, "enabled"),
            hours: a.get("hours").and_then(Value::as_number),
        }),
    };
    let context = PostSetupBootstrapContext {
        chat_id: "chat-1".to_owned(),
        profile_id: "profile-1".to_owned(),
        profile_token: None,
    };
    for _ in 0..2 {
        o.clone()
            .deliver_post_setup_bootstrap(context.clone(), request.clone())
            .await
            .unwrap();
    }
    let session = o.get_sessions_for_tests("chat-1");
    let preferences = profiles
        .get_profile("profile-1")
        .unwrap()
        .map(|p| p.preferences);
    let preference = |key| {
        preferences
            .as_ref()
            .and_then(|p| p.get(key).cloned())
            .unwrap_or(Value::Null)
    };
    // The expiry is counted from the time of the run, which stands still.
    let expires = match preference("autonomousExpiresAt") {
        Value::Number(at) => Value::from(NOW + (at - sb_rt::date_now())),
        other => other,
    };
    let sent = sent.0.borrow().clone();
    obj(vec![
        ("sent", array(sent)),
        ("session", session),
        ("autonomous", preference("autonomousMode")),
        ("expires", expires),
        (
            "active",
            Value::from(policy.is_autonomous_active("chat-1", Some("profile-1"))),
        ),
    ])
}

/// A channel that is gone.
struct Gone;

#[async_trait::async_trait(?Send)]
impl sb_contracts::channels::channel_core_interface::IChannelSender for Gone {
    async fn send_text(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Err(AppError::new("channel gone"))
    }
    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<sb_contracts::channels::channel_core_interface::SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Err(AppError::new("channel gone"))
    }
}

impl sb_contracts::channels::channel_interface::Channel for Gone {}

#[test]
fn the_recorded_recoveries_replay_equal() {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/recovery.log", logs.path())).unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W8-AG1/recovery.json");
    let cases = sb_replay::load(&fixture).unwrap();
    let report = sb_replay::replay(&cases, |case| {
        let (op, input) = (case.op.clone(), case.input.clone());
        let unhandled = Trace::default();
        let done: Waiting<()> = Waiting::pending();
        let (seen, ran) = (unhandled.clone(), done.clone());
        let hooks = Hooks {
            rejection: Box::new(move |_, thrown| {
                seen.borrow_mut()
                    .push(array(vec![s("unhandled"), s(&thrown.0)]));
                ran.settle(());
            }),
            ..Hooks::default()
        };
        Outcome::Ok(
            sb_rt::run_with(hooks, async move {
                use_virtual_time();
                match op.as_str() {
                    "writers" => writers(input).await,
                    "resume" => resume(input).await,
                    "retry" => retry(input, unhandled, done).await,
                    "bootstrap" => bootstrap(input).await,
                    "terminal" => terminal(input),
                    "consent" => array(
                        list(&input, "texts")
                            .iter()
                            .map(|t| Value::from(is_install_consent(t.as_str().unwrap()).unwrap()))
                            .collect(),
                    ),
                    other => panic!("unknown op {other}"),
                }
            })
            .unwrap(),
        )
    });
    assert!(report.failed == 0, "{report}");
}

fn replay_value(r: &ReplayStart) -> Value {
    let (status, reason) = match r {
        ReplayStart::Resumed { .. } => ("resumed", None),
        ReplayStart::NotFound { reason } => ("not_found", reason.as_deref()),
        ReplayStart::Error { reason } => ("error", reason.as_deref()),
    };
    obj(vec![
        ("status", s(status)),
        ("reason", reason.map_or(Value::Null, s)),
    ])
}

async fn carried_of(r: ReplayStart) -> Value {
    match r {
        ReplayStart::Resumed { carried } => Value::from(carried.await.unwrap()),
        _ => Value::Null,
    }
}

struct Tasks {
    spec: Value,
    trace: Trace,
}

impl TaskControl for Tasks {
    fn submit(
        &self,
        _: String,
        _: String,
        _: String,
        _: Option<sb_contracts::traits::TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        Err(AppError::new("unused"))
    }
    fn get_status(&self, task_id: String) -> Result<Option<Task>, AppError> {
        self.trace
            .borrow_mut()
            .push(array(vec![s("getStatus"), s(&task_id)]));
        let Some(t) = self.spec.get("task").filter(|t| **t != Value::Null) else {
            return Ok(None);
        };
        Ok(Some(Task {
            estimated_cost_usd: None,
            id: text(t, "id").unwrap(),
            chat_id: text(t, "chatId").unwrap(),
            channel_type: text(t, "channelType").unwrap(),
            conversation_id: text(t, "conversationId"),
            monitor_scope: None,
            user_id: text(t, "userId"),
            goal_root_id: None,
            agent_id: None,
            campaign_id: None,
            title: JsString::new(),
            status: TaskStatus::parse(&text(t, "status").unwrap()).unwrap(),
            prompt: t
                .get("prompt")
                .and_then(Value::as_str)
                .cloned()
                .unwrap_or_default(),
            result: None,
            verification: None,
            error: None,
            progress: Vec::new(),
            created_at: 0.0,
            updated_at: 0.0,
            cancel_reason: None,
            completed_at: None,
            parent_id: None,
            origin: None,
            trigger_name: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_tree: None,
            force_shared_planning: None,
            user_content: None,
            attachments: None,
            orchestrator: None,
        }))
    }
    fn list_active_tasks(&self, _: String) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }
    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }
    fn fail(&self, task_id: String, error: String) -> Result<(), AppError> {
        self.trace
            .borrow_mut()
            .push(array(vec![s("fail"), s(&task_id), s(&error)]));
        match text(&self.spec, "failThrows") {
            Some(message) => Err(AppError::new(message)),
            None => Ok(()),
        }
    }
}

/// A budget manager whose stored configuration sets the interactive budget and nothing else.
struct Configured(f64);

impl BudgetConfigStorage for Configured {
    fn set_budget_config(&self, _: &str, _: &str) -> Result<(), AppError> {
        unreachable!()
    }
    fn get_all_budget_config(&self) -> Result<Object, AppError> {
        Ok([("interactiveTokenBudget", s(&self.0.to_string()))]
            .into_iter()
            .collect())
    }
}

impl BudgetStorage for Configured {
    fn capabilities(&self) -> StorageCapabilities {
        StorageCapabilities::default()
    }
    fn budget_transaction(
        &self,
        work: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        work()
    }
    fn sum_budget_since(&self, _: f64) -> Result<f64, AppError> {
        unreachable!()
    }
    fn sum_budget_by_source(&self, _: f64) -> Result<Object, AppError> {
        unreachable!()
    }
    fn insert_budget_entry(&self, _: BudgetEntry) -> Result<(), AppError> {
        unreachable!()
    }
    fn insert_budget_entry_with_source(&self, _: BudgetEntry) -> Result<(), AppError> {
        unreachable!()
    }
    fn sum_budget_for_source(&self, _: &str, _: f64) -> Result<f64, AppError> {
        unreachable!()
    }
    fn sum_budget_since_for_agent(&self, _: f64, _: &str) -> Result<f64, AppError> {
        unreachable!()
    }
    fn get_daily_history(&self, _: f64) -> Result<Vec<DailyHistoryRow>, AppError> {
        unreachable!()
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
        unreachable!()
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

struct Quiet;

impl BudgetEventBus for Quiet {
    fn emit(&self, _: BudgetEvent) -> Result<(), AppError> {
        Ok(())
    }
}

fn budget_of(budget: f64) -> Rc<UnifiedBudgetManager> {
    Rc::new(UnifiedBudgetManager::new(
        Rc::new(Configured(budget)),
        Rc::new(Quiet),
        Some(Rc::new(|_: &str| None)),
        BudgetProcessOptions::default(),
    ))
}
