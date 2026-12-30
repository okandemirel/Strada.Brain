//! `tasks/checkpoint-replay.test.ts`. The command handler and the task manager it drives belong
//! to a later unit, so both are stood in for here: the manager behind `ReplayTasks` and
//! `TaskEvents`, the handler by [`Rig`], which calls this crate in the order
//! `command-handler.ts` does. The checkpoint store is the real one.
//!
//! The handler's reading of a plain sentence (`parseRecoveryIntent`) is not ported: a sentence
//! that asks to go on enters at [`Rig::plain_sentence`], past that reading, and the cases that
//! only judge the reading have no counterpart.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::tasks::types::{Task, TaskCancelReason, TaskStatus};
use sb_goals::tasks::checkpoint_replay::{
    CheckpointStore, ReplayHolds, ReplayStart, ReplayTasks, TaskEventListener, TaskEvents,
    forget_finished_checkpoints, replay_by_hand, replayable_checkpoint, restore_failed_replay,
    running_attempt, still_running_notice,
};
use sb_js::JsString;
use sb_records::checkpoint_store::{Checkpoint, CheckpointStage, TaskCheckpointStore};
use sb_replay::TempDir;
use sb_rt::yield_now;
use sb_sqlite::Db;

const CHAT: &str = "chat-1";
const PROMPT: &str = "Build the invoice page";

/// The rows of `tasks.db`, in memory.
#[derive(Default)]
struct Manager {
    rows: RefCell<Vec<Task>>,
    listeners: RefCell<Vec<(&'static str, Rc<TaskEventListener>)>>,
    holds: ReplayHolds,
    /// Why a read of a row throws.
    unreadable: Cell<Option<&'static str>>,
}

impl Manager {
    fn load(&self, id: &str) -> Option<Task> {
        self.rows.borrow().iter().find(|t| t.id == id).cloned()
    }

    fn status(&self, id: &str) -> Option<TaskStatus> {
        self.load(id).map(|t| t.status)
    }

    fn change(&self, id: &str, edit: impl FnOnce(&mut Task)) {
        if let Some(task) = self.rows.borrow_mut().iter_mut().find(|t| t.id == id) {
            edit(task);
        }
    }

    fn emit(&self, event: &str, id: &str) {
        self.heard(event, id).unwrap();
    }

    fn heard(&self, event: &str, id: &str) -> Result<(), AppError> {
        let heard: Vec<Rc<TaskEventListener>> = self
            .listeners
            .borrow()
            .iter()
            .filter(|(name, _)| *name == event)
            .map(|(_, listener)| listener.clone())
            .collect();
        for listener in heard {
            listener(id)?;
        }
        Ok(())
    }

    fn complete(&self, id: &str) {
        self.change(id, |t| t.status = TaskStatus::Completed);
        self.emit("task:completed", id);
    }

    fn cancel(&self, id: &str, reason: TaskCancelReason) {
        self.change(id, |t| {
            t.status = TaskStatus::Cancelled;
            t.cancel_reason = Some(reason);
        });
        self.emit("task:cancelled", id);
    }

    /// The newest blocked row of the chat.
    fn blocked(&self) -> Option<Task> {
        self.rows
            .borrow()
            .iter()
            .filter(|t| t.status == TaskStatus::Blocked)
            .max_by(|a, b| a.created_at.total_cmp(&b.created_at))
            .cloned()
    }
}

impl ReplayTasks for Manager {
    fn replay_holds(&self) -> &ReplayHolds {
        &self.holds
    }

    fn get_status(&self, id: &str) -> Result<Option<Task>, AppError> {
        match self.unreadable.get() {
            Some(why) => Err(AppError::new(why)),
            None => Ok(self.load(id)),
        }
    }

    fn find_lineage_root_id(&self, id: &str) -> Result<Option<String>, AppError> {
        let Some(mut current) = self.load(id) else {
            return Ok(None);
        };
        while let Some(parent) = current.parent_id.as_deref().and_then(|p| self.load(p)) {
            current = parent;
        }
        Ok(Some(current.id))
    }

    fn find_latest_lineage_task(&self, root_id: &str) -> Result<Option<Task>, AppError> {
        let rows = self.rows.borrow().clone();
        let root_of = |id: &str| self.find_lineage_root_id(id).unwrap();
        Ok(rows
            .into_iter()
            .filter(|t| t.id != root_id && root_of(&t.id).as_deref() == Some(root_id))
            .max_by(|a, b| a.created_at.total_cmp(&b.created_at)))
    }

    fn set_aside_blocked(&self, id: &str) -> Result<(), AppError> {
        self.change(id, |t| {
            if t.status == TaskStatus::Blocked {
                t.status = TaskStatus::Failed;
            }
        });
        Ok(())
    }
}

impl TaskEvents for Manager {
    fn on(&self, event: &'static str, listener: Box<TaskEventListener>) {
        self.listeners.borrow_mut().push((event, listener.into()));
    }
}

/// What the next `continueFromCheckpoint` answers; a replay that completes when not set.
enum Answer {
    Refused(&'static str),
    NeverSettles,
}

struct Rig {
    manager: Rc<Manager>,
    store: Rc<TaskCheckpointStore>,
    said: RefCell<Vec<String>>,
    /// The calls of `continueFromCheckpoint`: chat and task id.
    continued: RefCell<Vec<(String, String)>>,
    /// The calls of `resubmitBlockedTask`.
    resubmitted: RefCell<Vec<String>>,
    next: Cell<Option<Answer>>,
    _dir: TempDir,
}

/// Lets detached work run to its end.
async fn settle() {
    for _ in 0..20 {
        yield_now().await;
    }
}

impl Rig {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let path = format!("{}/checkpoints.db", dir.path());
        let mut store = TaskCheckpointStore::new(Db::spawn().unwrap(), path)
            .with_strada_home(dir.path().to_string());
        store.initialize().unwrap();
        Rig {
            manager: Rc::default(),
            store: Rc::new(store),
            said: RefCell::default(),
            continued: RefCell::default(),
            resubmitted: RefCell::default(),
            next: Cell::new(None),
            _dir: dir,
        }
    }

    fn tasks(&self) -> Rc<dyn ReplayTasks> {
        self.manager.clone()
    }

    fn checkpoints(&self) -> Rc<dyn CheckpointStore> {
        self.store.clone()
    }

    fn task(&self, id: &str, status: TaskStatus) {
        self.task_at(id, status, sb_rt::date_now(), None);
    }

    fn task_at(&self, id: &str, status: TaskStatus, created_at: f64, parent: Option<&str>) {
        self.manager.rows.borrow_mut().push(Task {
            id: id.to_owned(),
            chat_id: CHAT.to_owned(),
            channel_type: "cli".to_owned(),
            conversation_id: None,
            monitor_scope: None,
            user_id: None,
            goal_root_id: None,
            agent_id: None,
            campaign_id: None,
            title: id.into(),
            status,
            prompt: PROMPT.into(),
            result: None,
            verification: None,
            error: None,
            progress: Vec::new(),
            created_at,
            updated_at: created_at,
            cancel_reason: None,
            completed_at: None,
            parent_id: parent.map(str::to_owned),
            origin: None,
            trigger_name: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_tree: None,
            force_shared_planning: None,
            user_content: None,
            attachments: None,
            orchestrator: None,
        });
    }

    async fn save(&self, checkpoint: Checkpoint) {
        self.store.save(&checkpoint).await.unwrap();
    }

    async fn checkpoint_at(&self, task_id: &str, timestamp: f64) {
        self.save(Checkpoint::new(
            task_id,
            CHAT,
            timestamp,
            CheckpointStage::ProviderFailed,
            PROMPT,
            Vec::new(),
        ))
        .await;
    }

    async fn checkpoint(&self, task_id: &str) {
        self.checkpoint_at(task_id, sb_rt::date_now()).await;
    }

    async fn load(&self, task_id: &str) -> Option<Checkpoint> {
        self.store.load_by_task_id(&task_id.into()).await.unwrap()
    }

    fn said(&self) -> String {
        self.said.borrow().join("\n")
    }

    fn say(&self, text: impl Into<String>) {
        self.said.borrow_mut().push(text.into());
    }

    async fn latest(&self) -> Option<String> {
        replayable_checkpoint(self.checkpoints(), self.tasks(), CHAT.into(), None)
            .await
            .unwrap()
            .map(|cp| cp.task_id().unwrap().to_string_lossy())
    }

    fn refused_while_running(&self, run_id: &str) -> bool {
        let running = running_attempt(&*self.manager, run_id).unwrap();
        if let Some(task) = &running {
            self.say(still_running_notice(&task.id, task.status));
        }
        running.is_some()
    }

    async fn resume(self: &Rc<Self>, task_id: &str) {
        let answer = self.next.take();
        let (rig, id) = (self.clone(), task_id.to_owned());
        replay_by_hand(self.tasks(), task_id.to_owned(), move || async move {
            rig.continued.borrow_mut().push((CHAT.to_owned(), id));
            Ok(match answer {
                Some(Answer::Refused(reason)) => ReplayStart::Error {
                    reason: Some(reason.to_owned()),
                },
                answer => {
                    let carried = sb_rt::Task::pending();
                    if answer.is_none() {
                        carried.settle(Ok(true));
                    }
                    ReplayStart::Resumed { carried }
                }
            })
        })
        .await
        .unwrap();
        settle().await;
    }

    /// `/continue` and `/retry`: `replayLastCheckpoint`.
    async fn command(self: &Rc<Self>) {
        let Some(task_id) = self.latest().await else {
            let Some(blocked) = self.manager.blocked() else {
                self.say("No pending checkpoint found. Use /tasks to see recent activity.");
                return;
            };
            if !self.refused_while_running(&blocked.id) {
                self.resubmitted.borrow_mut().push(blocked.id);
            }
            return;
        };
        if !self.refused_while_running(&task_id) {
            self.resume(&task_id).await;
        }
    }

    /// `tryHandleImplicitRecovery` for a sentence that asks to go on.
    async fn plain_sentence(self: &Rc<Self>) -> bool {
        let Some(task_id) = self.latest().await else {
            return false;
        };
        if !self.refused_while_running(&task_id) {
            // `triggerCheckpointResume` looks once more.
            if !self.refused_while_running(&task_id) {
                self.resume(&task_id).await;
            }
        }
        true
    }

    async fn ask(self: &Rc<Self>, by: By) {
        match by {
            By::Command => self.command().await,
            By::Sentence => {
                self.plain_sentence().await;
            }
        }
    }

    fn continued_count(&self) -> usize {
        self.continued.borrow().len()
    }
}

#[derive(Clone, Copy)]
enum By {
    Command,
    Sentence,
}

fn run(test: impl AsyncFnOnce(Rc<Rig>) + 'static) {
    sb_rt::run(async move { test(Rc::new(Rig::new())).await }).unwrap();
}

fn reports_the_running_task_instead(by: By) {
    run(async move |rig| {
        rig.task("task_live", TaskStatus::Executing);
        rig.checkpoint("task_live").await;

        rig.ask(by).await;

        assert_eq!(rig.continued_count(), 0);
        assert!(rig.said().contains("task_live"));
        assert!(rig.said().contains("executing"));
        assert!(rig.load("task_live").await.is_some());
    });
}

#[test]
fn continue_reports_the_running_task_instead() {
    reports_the_running_task_instead(By::Command);
}

#[test]
fn retry_reports_the_running_task_instead() {
    reports_the_running_task_instead(By::Command);
}

#[test]
fn a_plain_devam_et_reports_the_running_task_instead() {
    reports_the_running_task_instead(By::Sentence);
}

#[test]
fn a_budget_sentence_reports_the_running_task_instead() {
    reports_the_running_task_instead(By::Sentence);
}

#[test]
fn the_same_for_a_step_of_a_running_supervised_task() {
    run(async |rig| {
        rig.task("task_live", TaskStatus::Executing);
        rig.checkpoint("task_live:node_2").await;
        rig.command().await;
        assert_eq!(rig.continued_count(), 0);
    });
}

#[test]
fn the_same_when_the_retry_of_an_older_checkpoint_is_what_is_running() {
    run(async |rig| {
        rig.task_at("task_old", TaskStatus::Blocked, 1.0, None);
        rig.task_at(
            "task_retry",
            TaskStatus::Pending,
            sb_rt::date_now(),
            Some("task_old"),
        );
        rig.checkpoint("task_old").await;
        rig.command().await;
        assert_eq!(rig.continued_count(), 0);
        assert!(rig.said().contains("task_retry"));
    });
}

#[test]
fn retry_without_a_checkpoint_does_not_resubmit_a_task_whose_later_attempt_is_running() {
    run(async |rig| {
        rig.task_at("task_old", TaskStatus::Blocked, 1.0, None);
        rig.task_at(
            "task_retry",
            TaskStatus::Executing,
            sb_rt::date_now(),
            Some("task_old"),
        );
        rig.command().await;
        assert!(rig.resubmitted.borrow().is_empty());
    });
}

#[test]
fn still_replays_a_blocked_task_and_an_interactive_run_that_has_no_task_row() {
    run(async |rig| {
        rig.task("task_blocked", TaskStatus::Blocked);
        rig.checkpoint_at("task_blocked", 1.0).await;
        rig.command().await;
        rig.checkpoint_at("taskrun_interactive", 2.0).await;
        rig.command().await;
        assert_eq!(rig.continued_count(), 2);
    });
}

fn sets_the_blocked_task_aside(by: By) {
    run(async move |rig| {
        rig.task("task_blocked", TaskStatus::Blocked);
        rig.checkpoint("task_blocked").await;
        rig.ask(by).await;
        assert_eq!(rig.continued_count(), 1);
        assert_eq!(rig.manager.status("task_blocked"), Some(TaskStatus::Failed));
    });
}

#[test]
fn by_continue() {
    sets_the_blocked_task_aside(By::Command);
}

#[test]
fn by_retry() {
    sets_the_blocked_task_aside(By::Command);
}

#[test]
fn by_a_plain_devam_et() {
    sets_the_blocked_task_aside(By::Sentence);
}

#[test]
fn by_a_budget_sentence() {
    sets_the_blocked_task_aside(By::Sentence);
}

#[test]
fn but_stays_blocked_when_the_replay_did_not_start() {
    run(async |rig| {
        rig.next.set(Some(Answer::Refused("resume_in_flight")));
        rig.task("task_blocked", TaskStatus::Blocked);
        rig.checkpoint("task_blocked").await;
        rig.command().await;
        assert_eq!(
            rig.manager.status("task_blocked"),
            Some(TaskStatus::Blocked)
        );
    });
}

fn row_is_dropped(status: TaskStatus) {
    run(async move |rig| {
        rig.task("task_done", status);
        rig.checkpoint("task_done").await;
        rig.checkpoint("task_done:node_1").await;

        assert!(!rig.plain_sentence().await);
        rig.command().await;

        assert_eq!(rig.continued_count(), 0);
        assert!(rig.said().contains("No pending checkpoint"));
        assert!(rig.load("task_done").await.is_none());
        assert!(rig.load("task_done:node_1").await.is_none());
    });
}

#[test]
fn a_completed_tasks_row_is_dropped_by_command_and_by_a_plain_sentence() {
    row_is_dropped(TaskStatus::Completed);
}

#[test]
fn a_cancelled_tasks_row_is_dropped_by_command_and_by_a_plain_sentence() {
    row_is_dropped(TaskStatus::Cancelled);
}

#[test]
fn does_not_hide_a_newer_blocked_task_from_retry() {
    run(async |rig| {
        rig.task_at("task_done", TaskStatus::Completed, 1.0, None);
        rig.checkpoint("task_done").await;
        rig.task("task_stuck", TaskStatus::Blocked);
        rig.command().await;
        assert_eq!(*rig.resubmitted.borrow(), ["task_stuck"]);
    });
}

#[test]
fn falls_through_to_an_older_checkpoint_that_is_still_unfinished() {
    run(async |rig| {
        rig.task_at("task_stuck", TaskStatus::Blocked, 1.0, None);
        rig.checkpoint_at("task_stuck", 1.0).await;
        rig.task("task_done", TaskStatus::Completed);
        rig.checkpoint_at("task_done", 2.0).await;
        rig.command().await;
        assert_eq!(
            *rig.continued.borrow(),
            [(CHAT.to_owned(), "task_stuck".to_owned())]
        );
    });
}

const LINEAGE: [&str; 4] = ["task_0", "task_1", "task_1:node_1", "task_10"];

async fn left(rig: &Rig, ids: &[&'static str]) -> Vec<&'static str> {
    let mut left = Vec::new();
    for &id in ids {
        if rig.load(id).await.is_some() {
            left.push(id);
        }
    }
    left
}

fn watch(rig: &Rig) {
    let tasks: Rc<dyn TaskEvents> = rig.manager.clone();
    forget_finished_checkpoints(&tasks, rig.checkpoints());
}

fn removes_the_checkpoints(end: fn(&Manager)) {
    run(async move |rig| {
        rig.task_at("task_0", TaskStatus::Failed, 1.0, None);
        rig.task_at(
            "task_1",
            TaskStatus::Executing,
            sb_rt::date_now(),
            Some("task_0"),
        );
        rig.task("task_10", TaskStatus::Blocked);
        for id in LINEAGE {
            rig.checkpoint(id).await;
        }
        watch(&rig);

        end(&rig.manager);
        settle().await;

        assert_eq!(left(&rig, &LINEAGE).await, ["task_10"]);
    });
}

#[test]
fn when_it_completes_its_own_its_steps_and_its_earlier_attempts() {
    removes_the_checkpoints(|manager| manager.complete("task_1"));
}

#[test]
fn when_it_is_cancelled_its_own_its_steps_and_its_earlier_attempts() {
    removes_the_checkpoints(|manager| manager.cancel("task_1", TaskCancelReason::User));
}

#[test]
fn keeps_the_rows_of_an_attempt_the_campaign_cancelled_only_to_resubmit() {
    run(async |rig| {
        rig.task("task_1", TaskStatus::Executing);
        rig.checkpoint("task_1").await;
        watch(&rig);
        rig.manager.cancel("task_1", TaskCancelReason::Superseded);
        settle().await;
        assert_eq!(left(&rig, &["task_1"]).await, ["task_1"]);
    });
}

#[test]
fn a_task_row_that_cannot_be_read_reaches_whoever_ends_the_task() {
    run(async |rig| {
        rig.task("task_1", TaskStatus::Executing);
        rig.checkpoint("task_1").await;
        watch(&rig);
        rig.manager.unreadable.set(Some("disk I/O error"));
        for (event, left_over) in [("task:cancelled", 1), ("task:completed", 0)] {
            let error = rig.manager.heard(event, "task_1").unwrap_err();
            assert_eq!(error.message, "disk I/O error");
            settle().await;
            // Completion clears the row before it reads the parent; a cancel reads the reason first.
            assert_eq!(left(&rig, &["task_1"]).await.len(), left_over, "{event}");
        }
    });
}

/// Takes `task_1`'s checkpoint as a dispatched replay does and returns it.
async fn taken(rig: &Rig) -> Checkpoint {
    let cp = rig.load("task_1").await.unwrap();
    rig.store.clear(&"task_1".into()).await.unwrap();
    cp
}

async fn back(rig: &Rig, cp: Checkpoint, dispatched_at: f64) {
    let store = rig.store.clone();
    restore_failed_replay(
        rig.checkpoints(),
        move |kept: Checkpoint| async move {
            store.save(&kept).await.unwrap();
            Ok(())
        },
        cp,
        dispatched_at,
    )
    .await
    .unwrap();
}

fn budget_stop(task_id: &str, message: &str, touched: &[&str]) -> Checkpoint {
    Checkpoint::new(
        task_id,
        CHAT,
        2000.0,
        CheckpointStage::BudgetExceeded,
        message,
        touched.iter().map(|t| JsString::from(*t)).collect(),
    )
}

fn stage(cp: &Checkpoint) -> String {
    cp.stage().unwrap().to_string_lossy()
}

#[test]
fn as_the_newer_one_the_run_saved_linked_to_the_task_and_not_left_twice() {
    run(async |rig| {
        rig.checkpoint_at("task_1", 1.0).await;
        let cp = taken(&rig).await;
        rig.save(budget_stop("taskrun_replay", PROMPT, &["src/invoice.ts"]))
            .await;

        back(&rig, cp, 1000.0).await;

        assert!(rig.load("taskrun_replay").await.is_none());
        let restored = rig.load("task_1").await.unwrap();
        assert_eq!(stage(&restored), "budget_exceeded");
        let touched = restored.as_object().get("touchedFiles").cloned();
        assert_eq!(
            touched,
            Some(sb_js::json::Value::Array(vec!["src/invoice.ts".into()]))
        );
    });
}

#[test]
fn as_it_was_beside_a_checkpoint_of_other_work() {
    run(async |rig| {
        rig.checkpoint_at("task_1", 1.0).await;
        let cp = taken(&rig).await;
        rig.save(budget_stop("taskrun_other", "Add a CSV export", &[]))
            .await;

        back(&rig, cp, 1000.0).await;

        assert!(rig.load("taskrun_other").await.is_some());
        assert_eq!(stage(&rig.load("task_1").await.unwrap()), "provider_failed");
    });
}

fn described_as_being_replayed(status: TaskStatus) {
    run(async move |rig| {
        rig.task("task_held", status);
        rig.checkpoint("task_held").await;
        rig.next.set(Some(Answer::NeverSettles));
        rig.command().await;
        rig.checkpoint("task_held").await; // the replay's own rolling checkpoint
        rig.said.borrow_mut().clear();

        rig.command().await;

        assert_eq!(rig.continued_count(), 1);
        assert!(rig.said().contains("being replayed"));
        assert!(!rig.said().contains("/cancel"));
    });
}

#[test]
fn a_blocked_one() {
    described_as_being_replayed(TaskStatus::Blocked);
}

#[test]
fn a_failed_one() {
    described_as_being_replayed(TaskStatus::Failed);
}
