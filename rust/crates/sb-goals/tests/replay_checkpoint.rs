//! `checkpoint-replay` against what the original recorded: the calls on the manager and the
//! store, and the turn of the queue each happened in.

#![allow(clippy::unwrap_used)]

mod support;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::tasks::types::{Task, TaskCancelReason, TaskStatus};
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::checkpoint_replay as replay;
use sb_goals::tasks::checkpoint_replay::{
    CheckpointStore, ReplayHolds, ReplayStart, ReplayTasks, TaskEventListener, TaskEvents,
};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_log::logger::{create_logger, get_log_ring_buffer};
use sb_records::checkpoint_store::Checkpoint;
use sb_replay::{Case, Outcome, TempDir, assert_replay};
use sb_rt::{start, yield_now};
use support::*;

const IDS: [&str; 4] = ["t1", "t2", "t3", "t4"];

type Listeners = RefCell<HashMap<&'static str, Vec<Rc<TaskEventListener>>>>;

struct World {
    input: Value,
    turn: Cell<u32>,
    events: RefCell<Vec<Value>>,
    warned: Cell<usize>,
    marker: String,
    stored: RefCell<Vec<Value>>,
    listeners: Listeners,
    holds: ReplayHolds,
}

impl World {
    /// Warnings are seen when the next thing is, so each carries the turn it was logged in only
    /// if it is drained then: `drain` runs after every turn.
    fn drain(&self) {
        let ring = get_log_ring_buffer();
        let from = ring
            .iter()
            .rposition(|e| e.message.to_string_lossy() == self.marker)
            .map_or(0, |at| at + 1);
        for entry in ring.iter().skip(from + self.warned.get()) {
            self.warned.set(self.warned.get() + 1);
            let meta = entry.meta.clone().map_or(Value::Null, |m| {
                json::parse_js(&json::stringify(&Value::Object(m)).unwrap().into()).unwrap()
            });
            self.push(vec!["warn".into(), string(entry.message.clone()), meta]);
        }
    }

    fn push(&self, what: Vec<Value>) {
        let mut event = vec![number(f64::from(self.turn.get()))];
        event.extend(what);
        self.events.borrow_mut().push(Value::Array(event));
    }

    fn see(&self, what: Vec<Value>) {
        self.drain();
        self.push(what);
    }

    fn failing(&self, what: &str) -> Result<(), AppError> {
        if opt_text(&self.input, "fail").as_deref() == Some(what) {
            return Err(AppError::new(format!("{what} failed")));
        }
        Ok(())
    }

    fn row(&self, id: &str) -> Option<&Value> {
        get(&self.input, "rows").and_then(|rows| get(rows, id))
    }

    fn task(&self, id: &str) -> Option<Task> {
        self.row(id).map(|row| {
            task(
                &text(row, "id"),
                TaskStatus::parse(&text(row, "status")).unwrap(),
                opt_text(row, "parentId"),
                opt_text(row, "cancelReason").and_then(|r| TaskCancelReason::parse(&r)),
            )
        })
    }
}

fn task(
    id: &str,
    status: TaskStatus,
    parent_id: Option<String>,
    cancel_reason: Option<TaskCancelReason>,
) -> Task {
    Task {
        id: id.to_owned(),
        chat_id: "c1".to_owned(),
        channel_type: "cli".to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
        title: JsString::new(),
        status,
        prompt: JsString::new(),
        result: None,
        verification: None,
        error: None,
        progress: Vec::new(),
        created_at: 0.0,
        updated_at: 0.0,
        cancel_reason,
        completed_at: None,
        parent_id,
        origin: None,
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

impl ReplayTasks for World {
    fn replay_holds(&self) -> &ReplayHolds {
        &self.holds
    }

    fn get_status(&self, id: &str) -> Result<Option<Task>, AppError> {
        self.see(vec!["getStatus".into(), string(id)]);
        Ok(self.task(id))
    }

    fn find_lineage_root_id(&self, id: &str) -> Result<Option<String>, AppError> {
        self.see(vec!["root".into(), string(id)]);
        Ok(self.row(id).and_then(|row| opt_text(row, "root")))
    }

    fn find_latest_lineage_task(&self, id: &str) -> Result<Option<Task>, AppError> {
        self.see(vec!["latest".into(), string(id)]);
        Ok(self
            .row(id)
            .and_then(|row| opt_text(row, "latest"))
            .and_then(|latest| self.task(&latest)))
    }

    fn set_aside_blocked(&self, id: &str) -> Result<(), AppError> {
        self.see(vec!["setAside".into(), string(id)]);
        self.failing("setAside")
    }
}

impl TaskEvents for World {
    fn on(&self, event: &'static str, listener: Box<TaskEventListener>) {
        self.listeners
            .borrow_mut()
            .entry(event)
            .or_default()
            .push(listener.into());
    }
}

struct Store(Rc<World>);

/// An `async` method of the fake: its body runs at the call.
fn now<T: 'static>(value: Result<T, AppError>) -> LocalFuture<'static, Result<T, AppError>> {
    Box::pin(std::future::ready(value))
}

impl CheckpointStore for Store {
    fn load_latest(
        &self,
        chat: &JsString,
        user: Option<&JsString>,
    ) -> LocalFuture<'static, Result<Option<Checkpoint>, AppError>> {
        let world = &self.0;
        world.see(vec![
            "load".into(),
            string(chat.clone()),
            or_null(user.cloned(), Value::String),
        ]);
        now(world.failing("load").map(|()| {
            let mut stored = world.stored.borrow_mut();
            (!stored.is_empty()).then(|| checkpoint(&stored.remove(0)))
        }))
    }

    fn clear(&self, id: &JsString) -> LocalFuture<'static, Result<(), AppError>> {
        self.0.see(vec!["clear".into(), string(id.clone())]);
        now(self.0.failing("clear"))
    }

    fn clear_run(&self, id: &str) -> LocalFuture<'static, Result<(), AppError>> {
        self.0.see(vec!["clearRun".into(), string(id)]);
        now(self.0.failing("clearRun"))
    }
}

fn checkpoint(value: &Value) -> Checkpoint {
    match value {
        Value::Object(object) => Checkpoint::from_object(object.clone()),
        _ => panic!("not a checkpoint"),
    }
}

/// The recorder's `await turns(n)`, a call of an `async` function.
async fn turns(n: f64) {
    start(async move {
        for _ in 0..n as u32 {
            yield_now().await;
        }
    })
    .await;
}

fn probe(world: &Rc<World>) {
    let held: Vec<Value> = IDS
        .iter()
        .filter(|id| replay::replay_in_flight(&**world, id))
        .map(|id| string(*id))
        .collect();
    let running = replay::running_attempt(&**world, &text(&world.input, "run")).unwrap();
    world.see(vec![
        "inFlight".into(),
        Value::Array(held),
        or_null(running, |t| string(t.id.as_str())),
    ]);
}

async fn operate(world: Rc<World>) -> Result<Value, AppError> {
    let input = world.input.clone();
    let tasks: Rc<dyn ReplayTasks> = world.clone();
    let store: Rc<dyn CheckpointStore> = Rc::new(Store(world.clone()));
    let run = text(&input, "run");
    Ok(match text(&input, "op").as_str() {
        "replayable" => {
            let found = start(replay::replayable_checkpoint(
                store,
                tasks,
                js(&input, "chat"),
                opt_js(&input, "user"),
            ))
            .await?;
            found.map_or(Value::Null, |cp| Value::Object(cp.into_object()))
        }
        "forget" => {
            let events: Rc<dyn TaskEvents> = world.clone();
            replay::forget_finished_checkpoints(&events, store);
            for event in list(&input, "events") {
                let listeners = world
                    .listeners
                    .borrow()
                    .get(text(event, "event").as_str())
                    .cloned()
                    .unwrap_or_default();
                for listener in listeners {
                    listener(&text(event, "id"))?;
                }
            }
            Value::Null
        }
        "byHand" => {
            let outcome = text(&input, "outcome");
            let inner = world.clone();
            let started = start(replay::replay_by_hand(tasks, run, move || async move {
                let input = &inner.input;
                inner.see(vec!["start".into()]);
                turns(num(input, "startAfter")).await;
                probe(&inner);
                match outcome.as_str() {
                    "throws" => Err(AppError::new("start failed")),
                    "not_found" => Ok(ReplayStart::NotFound { reason: None }),
                    "error" => Ok(ReplayStart::Error { reason: None }),
                    _ => {
                        let world = inner.clone();
                        let carried = start(async move {
                            turns(num(&world.input, "carryAfter")).await;
                            match get(&world.input, "carried") {
                                Some(Value::Bool(done)) => Ok(*done),
                                _ => Err(AppError {
                                    name: "TypeError".to_owned(),
                                    ..AppError::new("carried failed")
                                }),
                            }
                        });
                        Ok(ReplayStart::Resumed { carried })
                    }
                }
            }))
            .await?;
            let status = match started {
                ReplayStart::Resumed { .. } => "resumed",
                ReplayStart::NotFound { .. } => "not_found",
                ReplayStart::Error { .. } => "error",
            };
            world.see(vec!["answered".into(), status.into()]);
            for _ in 0..12 {
                probe(&world);
                yield_now().await;
            }
            Value::Null
        }
        "observe" => {
            if flag(&input, "outside") {
                replay::note_replayed_run(true);
            }
            let inner = world.clone();
            let completed = start(replay::observe_replay(move || async move {
                inner.see(vec!["run".into()]);
                for note in list(&inner.input, "notes") {
                    turns(num(note, "after")).await;
                    let done = flag(note, "completed");
                    replay::note_replayed_run(done);
                    inner.see(vec!["note".into(), Value::Bool(done)]);
                }
                if flag(&inner.input, "throws") {
                    return Err(AppError::new("run failed"));
                }
                Ok(())
            }))
            .await?;
            Value::Bool(completed)
        }
        "restore" => {
            let inner = world.clone();
            let pinned = sb_rt::date_now();
            start(replay::restore_failed_replay(
                store,
                move |cp: Checkpoint| {
                    let stamp = cp.timestamp().unwrap();
                    inner.see(vec![
                        "save".into(),
                        string(cp.task_id().unwrap().clone()),
                        string(cp.text("lastUserMessage").unwrap().clone()),
                        if stamp >= pinned {
                            "<now>".into()
                        } else {
                            number(stamp)
                        },
                        or_null(cp.user_id().cloned(), Value::String),
                    ]);
                    std::future::ready(inner.failing("save"))
                },
                checkpoint(get(&input, "cp").unwrap()),
                num(&input, "dispatchedAt"),
            ))
            .await?;
            Value::Null
        }
        _ => {
            let running = replay::running_attempt(&*tasks, &run)?;
            or_null(running, |t| {
                string(replay::still_running_notice(&t.id, t.status).as_str())
            })
        }
    })
}

async fn scenario(world: Rc<World>) -> Value {
    let going = Rc::new(Cell::new(true));
    let ticker = {
        let (world, going) = (world.clone(), going.clone());
        start(async move {
            while going.get() && world.turn.get() < 80 {
                yield_now().await;
                world.drain();
                world.turn.set(world.turn.get() + 1);
            }
        })
    };
    match operate(world.clone()).await {
        Ok(result) => world.see(vec!["done".into(), result]),
        Err(error) => world.see(vec![
            "threw".into(),
            error.name.as_str().into(),
            error.message.as_str().into(),
        ]),
    }
    turns(30.0).await;
    going.set(false);
    ticker.await;
    Value::Array(world.events.borrow().clone())
}

#[test]
fn checkpoint_replay_replays() {
    let temp = TempDir::new().unwrap();
    let logger = create_logger("debug", &format!("{}/log.log", temp.path())).unwrap();
    let cases = Cell::new(0);
    for file in ["checkpoint.json", "checkpoint-heldout.json"] {
        assert_replay(&fixture(file), |case: &Case| {
            cases.set(cases.get() + 1);
            let marker = format!("case {}", cases.get());
            logger
                .log(sb_log::Level::Info, marker.as_str(), None)
                .unwrap();
            let world = Rc::new(World {
                input: case.input.clone(),
                turn: Cell::new(0),
                events: RefCell::default(),
                warned: Cell::new(0),
                marker,
                stored: RefCell::new(
                    get(&case.input, "stored")
                        .and_then(Value::as_array)
                        .map(<[Value]>::to_vec)
                        .unwrap_or_default(),
                ),
                listeners: RefCell::default(),
                holds: ReplayHolds::default(),
            });
            Outcome::ok(sb_rt::run(scenario(world)).unwrap())
        });
    }
}
