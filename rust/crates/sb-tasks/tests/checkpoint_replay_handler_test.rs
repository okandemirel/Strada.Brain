//! The cases of `tasks/checkpoint-replay.test.ts` that go through the command handler, over
//! the real handler, task manager and stores. The orchestrator is a stand-in, as there.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::tasks::types::{TaskCommand, TaskStatus};
use sb_contracts::traits::CommandGate;
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::checkpoint_replay::ReplayStart;
use sb_js::JsString;
use sb_records::checkpoint_store::{Checkpoint, CheckpointStage, TaskCheckpointStore};
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_rt::date_now;
use sb_tasks::tasks::command_handler::{
    CommandBudget, CommandHandler, CommandHandlerDeps, CommandHandlerOptions, Resubmitted,
    ResumeOrchestrator,
};
use sb_turn::agents::orchestrator_write_gate::ChatWork;

use support::{Stores, js, run, task};

const CHAT: &str = "chat-1";
const PROMPT: &str = "Build the invoice page";

#[derive(Default)]
struct Said(RefCell<Vec<String>>);

#[async_trait::async_trait(?Send)]
impl IChannelSender for Said {
    async fn send_text(&self, _: &str, text: &JsString) -> Result<(), AppError> {
        self.0.borrow_mut().push(text.to_string_lossy());
        Ok(())
    }

    async fn send_markdown(
        &self,
        _: &str,
        markdown: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.0.borrow_mut().push(markdown.to_string_lossy());
        Ok(())
    }
}

impl Channel for Said {}

/// What the next replay answers.
#[derive(Clone, Copy, Default, PartialEq)]
enum Next {
    /// Resumed, and carried to completion.
    #[default]
    Carries,
    /// Resumed, and still running for as long as the test.
    Runs,
    /// Did not start.
    InFlight,
}

#[derive(Default)]
struct Replays {
    next: Cell<Next>,
    continued: RefCell<Vec<(String, String)>>,
    resubmitted: RefCell<Vec<String>>,
}

impl ResumeOrchestrator for Replays {
    fn continue_from_checkpoint(
        self: Rc<Self>,
        chat_id: String,
        task_id: String,
        _: Option<String>,
    ) -> LocalFuture<'static, Result<ReplayStart, AppError>> {
        self.continued.borrow_mut().push((chat_id, task_id));
        let next = self.next.take();
        Box::pin(async move {
            Ok(match next {
                Next::Carries => ReplayStart::Resumed {
                    carried: sb_rt::start(async { Ok(true) }),
                },
                Next::Runs => ReplayStart::Resumed {
                    carried: sb_rt::start(std::future::pending()),
                },
                Next::InFlight => ReplayStart::Error {
                    reason: Some("resume_in_flight".to_owned()),
                },
            })
        })
    }

    fn resubmit_blocked_task(
        self: Rc<Self>,
        task_id: String,
        _: Option<String>,
    ) -> LocalFuture<'static, Result<Resubmitted, AppError>> {
        self.resubmitted.borrow_mut().push(task_id);
        Box::pin(std::future::ready(Ok(Resubmitted {
            submitted: true,
            reason: None,
        })))
    }
}

struct Budget;

impl CommandBudget for Budget {
    fn set_interactive_token_budget(&self, _: f64) -> Result<(), AppError> {
        Ok(())
    }
}

struct World {
    stores: Stores,
    checkpoints: Rc<TaskCheckpointStore>,
    handler: Rc<CommandHandler>,
    replays: Rc<Replays>,
    said: Rc<Said>,
}

#[derive(Clone, Copy)]
enum By {
    Continue,
    Retry,
    Sentence,
    Budget,
}

impl World {
    fn new() -> Self {
        let stores = Stores::new();
        sb_log::logger::create_logger_with_console(
            "debug",
            &stores.dir.join("log"),
            Box::new(std::io::sink()),
        )
        .unwrap();
        let mut checkpoints =
            TaskCheckpointStore::new(stores.db.clone(), stores.dir.join("checkpoints.db"));
        checkpoints.initialize().unwrap();
        let checkpoints = Rc::new(checkpoints);
        let (manager, _) = stores.manager();
        let said: Rc<Said> = Rc::default();
        let replays: Rc<Replays> = Rc::default();
        let db = stores.db.clone();
        let chat_work: ChatWork =
            Rc::new(move || chat_work_store(&db).map_err(|e| AppError::new(e.to_string())));
        let handler = CommandHandler::new(CommandHandlerDeps {
            task_manager: manager,
            channel: said.clone(),
            provider_manager: None,
            dm_policy: None,
            user_profile_store: None,
            soul_loader: None,
            runtime_artifact_manager: None,
            project_scope_fingerprint: None,
            heartbeat_loop: None,
            chat_work,
            options: CommandHandlerOptions::default(),
        });
        handler.set_task_checkpoint_store(checkpoints.clone());
        handler.set_orchestrator(replays.clone());
        handler.set_unified_budget_manager(Rc::new(Budget));
        World {
            stores,
            checkpoints,
            handler,
            replays,
            said,
        }
    }

    fn task(&self, id: &str, status: TaskStatus, created_at: Option<f64>, parent: Option<&str>) {
        let mut row = task(id);
        row.title = id.into();
        row.status = status;
        row.prompt = PROMPT.into();
        row.created_at = created_at.unwrap_or(row.created_at);
        row.parent_id = parent.map(str::to_owned);
        self.stores.storage.save(&row).unwrap();
    }

    fn status(&self, id: &str) -> TaskStatus {
        self.stores.storage.load(id).unwrap().unwrap().status
    }

    async fn checkpoint(&self, task_id: &str, timestamp: Option<f64>) {
        self.checkpoints
            .save(&Checkpoint::new(
                task_id,
                CHAT,
                timestamp.unwrap_or_else(date_now),
                CheckpointStage::ProviderFailed,
                PROMPT,
                Vec::new(),
            ))
            .await
            .unwrap();
    }

    async fn kept(&self, task_id: &str) -> bool {
        self.checkpoints
            .load_by_task_id(&task_id.into())
            .await
            .unwrap()
            .is_some()
    }

    async fn command(&self, command: TaskCommand) {
        self.handler
            .handle(CHAT.to_owned(), command, Vec::new(), None, None)
            .await
            .unwrap();
    }

    async fn sentence(&self, text: &str) -> bool {
        self.handler
            .try_handle_implicit_recovery(CHAT.to_owned(), js(text), None, None)
            .await
            .unwrap()
    }

    async fn ask(&self, by: By) {
        match by {
            By::Continue => self.command(TaskCommand::Continue).await,
            By::Retry => self.command(TaskCommand::Retry).await,
            By::Sentence => {
                self.sentence("devam et").await;
            }
            By::Budget => {
                self.sentence("budget 500k").await;
            }
        }
    }

    fn said(&self) -> String {
        self.said.0.borrow().join("\n")
    }

    fn continued(&self) -> usize {
        self.replays.continued.borrow().len()
    }
}

/// A test over a world, which outlives the detached work a command leaves.
fn played(case: impl AsyncFnOnce(World) + 'static) {
    run(async move { case(World::new()).await });
}

// ---- a task that is still running is not replayed ----

fn reports_the_running_task(by: By) {
    played(async move |w| {
        w.task("task_live", TaskStatus::Executing, None, None);
        w.checkpoint("task_live", None).await;
        w.ask(by).await;
        assert_eq!(w.continued(), 0);
        assert!(w.said().contains("task_live") && w.said().contains("executing"));
        assert!(w.kept("task_live").await);
    });
}

#[test]
fn continue_reports_the_running_task_instead() {
    reports_the_running_task(By::Continue);
}

#[test]
fn retry_reports_the_running_task_instead() {
    reports_the_running_task(By::Retry);
}

#[test]
fn a_plain_devam_et_reports_the_running_task_instead() {
    reports_the_running_task(By::Sentence);
}

#[test]
fn a_budget_sentence_reports_the_running_task_instead() {
    reports_the_running_task(By::Budget);
}

#[test]
fn the_same_for_a_step_of_a_running_supervised_task() {
    played(async |w| {
        w.task("task_live", TaskStatus::Executing, None, None);
        w.checkpoint("task_live:node_2", None).await;
        w.command(TaskCommand::Continue).await;
        assert_eq!(w.continued(), 0);
    });
}

#[test]
fn the_same_when_the_retry_of_an_older_checkpoint_is_what_is_running() {
    played(async |w| {
        w.task("task_old", TaskStatus::Blocked, Some(1.0), None);
        w.task("task_retry", TaskStatus::Pending, None, Some("task_old"));
        w.checkpoint("task_old", None).await;
        w.command(TaskCommand::Retry).await;
        assert_eq!(w.continued(), 0);
        assert!(w.said().contains("task_retry"));
    });
}

#[test]
fn retry_without_a_checkpoint_does_not_resubmit_a_task_whose_later_attempt_is_running() {
    played(async |w| {
        w.task("task_old", TaskStatus::Blocked, Some(1.0), None);
        w.task("task_retry", TaskStatus::Executing, None, Some("task_old"));
        w.command(TaskCommand::Retry).await;
        assert!(w.replays.resubmitted.borrow().is_empty());
    });
}

#[test]
fn still_replays_a_blocked_task_and_an_interactive_run_that_has_no_task_row() {
    played(async |w| {
        w.task("task_blocked", TaskStatus::Blocked, None, None);
        w.checkpoint("task_blocked", Some(1.0)).await;
        w.command(TaskCommand::Continue).await;
        w.checkpoint("taskrun_interactive", Some(2.0)).await;
        w.command(TaskCommand::Continue).await;
        assert_eq!(w.continued(), 2);
    });
}

// ---- a blocked task replayed by hand is set aside ----

fn sets_the_blocked_task_aside(by: By) {
    played(async move |w| {
        w.task("task_blocked", TaskStatus::Blocked, None, None);
        w.checkpoint("task_blocked", None).await;
        w.ask(by).await;
        for _ in 0..8 {
            sb_rt::set_immediate().await;
        }
        assert_eq!(w.continued(), 1);
        assert_eq!(w.status("task_blocked"), TaskStatus::Failed);
    });
}

#[test]
fn a_blocked_task_is_set_aside_by_continue() {
    sets_the_blocked_task_aside(By::Continue);
}

#[test]
fn a_blocked_task_is_set_aside_by_retry() {
    sets_the_blocked_task_aside(By::Retry);
}

#[test]
fn a_blocked_task_is_set_aside_by_a_plain_devam_et() {
    sets_the_blocked_task_aside(By::Sentence);
}

#[test]
fn a_blocked_task_is_set_aside_by_a_budget_sentence() {
    sets_the_blocked_task_aside(By::Budget);
}

#[test]
fn but_stays_blocked_when_the_replay_did_not_start() {
    played(async |w| {
        w.replays.next.set(Next::InFlight);
        w.task("task_blocked", TaskStatus::Blocked, None, None);
        w.checkpoint("task_blocked", None).await;
        w.command(TaskCommand::Retry).await;
        assert_eq!(w.status("task_blocked"), TaskStatus::Blocked);
    });
}

// ---- a new request is not taken as recovery ----

fn leaves_for_the_task_queue(message: &'static str) {
    played(async move |w| {
        w.task("task_blocked", TaskStatus::Blocked, None, None);
        w.checkpoint("task_blocked", None).await;
        assert!(!w.sentence(message).await);
        assert_eq!(w.continued(), 0);
    });
}

#[test]
fn leaves_add_a_continue_button_for_the_task_queue_with_a_checkpoint_pending() {
    leaves_for_the_task_queue("Add a Continue button to the invoice page");
}

#[test]
fn leaves_do_not_continue_for_the_task_queue_with_a_checkpoint_pending() {
    leaves_for_the_task_queue("do not continue");
}

// ---- the checkpoint of finished or cancelled work is not replayed ----

fn drops_the_row_of(status: TaskStatus) {
    played(async move |w| {
        w.task("task_done", status, None, None);
        w.checkpoint("task_done", None).await;
        w.checkpoint("task_done:node_1", None).await;
        assert!(!w.sentence("devam et").await);
        w.command(TaskCommand::Continue).await;
        assert_eq!(w.continued(), 0);
        assert!(w.said().contains("No pending checkpoint"));
        assert!(!w.kept("task_done").await);
        assert!(!w.kept("task_done:node_1").await);
    });
}

#[test]
fn a_completed_tasks_row_is_dropped_by_command_and_by_a_plain_sentence() {
    drops_the_row_of(TaskStatus::Completed);
}

#[test]
fn a_cancelled_tasks_row_is_dropped_by_command_and_by_a_plain_sentence() {
    drops_the_row_of(TaskStatus::Cancelled);
}

#[test]
fn does_not_hide_a_newer_blocked_task_from_retry() {
    played(async |w| {
        w.task("task_done", TaskStatus::Completed, Some(1.0), None);
        w.checkpoint("task_done", None).await;
        w.task("task_stuck", TaskStatus::Blocked, None, None);
        w.command(TaskCommand::Retry).await;
        assert_eq!(*w.replays.resubmitted.borrow(), ["task_stuck"]);
    });
}

#[test]
fn falls_through_to_an_older_checkpoint_that_is_still_unfinished() {
    played(async |w| {
        w.task("task_stuck", TaskStatus::Blocked, Some(1.0), None);
        w.checkpoint("task_stuck", Some(1.0)).await;
        w.task("task_done", TaskStatus::Completed, None, None);
        w.checkpoint("task_done", Some(2.0)).await;
        w.command(TaskCommand::Continue).await;
        assert_eq!(
            *w.replays.continued.borrow(),
            [(CHAT.to_owned(), "task_stuck".to_owned())]
        );
    });
}

// ---- a budget report with no figure resumes the checkpoint ----

#[test]
fn a_budget_report_resumes_by_the_sentence_alone_without_touching_the_budget() {
    played(async |w| {
        w.task("task_blocked", TaskStatus::Blocked, None, None);
        w.checkpoint("task_blocked", None).await;
        assert!(w.sentence("bütçeyi artırdım devam et").await);
        assert_eq!(w.continued(), 1);
    });
}

// ---- a row under replay is described as being replayed, whatever its status ----

fn described_as_being_replayed(status: TaskStatus) {
    played(async move |w| {
        w.task("task_held", status, None, None);
        w.checkpoint("task_held", None).await;
        w.replays.next.set(Next::Runs);
        w.command(TaskCommand::Continue).await;
        // The replay's own rolling checkpoint.
        w.checkpoint("task_held", None).await;
        w.said.0.borrow_mut().clear();
        w.command(TaskCommand::Retry).await;
        assert_eq!(w.continued(), 1);
        assert!(w.said().contains("being replayed"), "{}", w.said());
        assert!(!w.said().contains("/cancel"));
    });
}

#[test]
fn a_blocked_row_under_replay_is_described_as_being_replayed() {
    described_as_being_replayed(TaskStatus::Blocked);
}

#[test]
fn a_failed_row_under_replay_is_described_as_being_replayed() {
    described_as_being_replayed(TaskStatus::Failed);
}
