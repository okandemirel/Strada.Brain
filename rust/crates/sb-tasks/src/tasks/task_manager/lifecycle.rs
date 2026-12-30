//! The manager's state and its status transitions.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_contracts::tasks::orchestrator_contract::{IBackgroundExecutor, IOrchestrator};
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_contracts::tasks::types::{
    ACTIVE_STATUSES, TERMINAL_STATUSES, TaskCancelReason, TaskId, TaskStatus,
    get_task_conversation_key,
};
use sb_goals::goals::goal_storage::GoalStorage;
use sb_goals::tasks::checkpoint_replay::{ReplayHolds, TaskEvents, forget_finished_checkpoints};
use sb_js::JsString;
use sb_js::json::stringify;
use sb_log::secret_patterns::{redact_secrets_js, sanitize_secrets};
use sb_records::checkpoint_store::{Checkpoint, CheckpointStage, TaskCheckpointStore};
use sb_records::store_error::StoreError;
use sb_records::tasks::task_storage::TaskStorage;
use sb_records::tasks::test_verdict::test_verdict_value;
use sb_rt::{AbortController, AbortReason, NodeEmitter, Thrown, date_now, detach, start};
use sb_values::agents::orchestrator_text_utils::strip_visible_provider_artifacts;
use sb_values::tasks::interruption::SUPERSEDED_BY_RETRY;

use super::events::TaskEvent;
use crate::Error;
use crate::js::{Level, log};
use crate::tasks::block_announcement::{AnnouncementKind, BlockAnnouncementHold};

pub(super) type Emitter = NodeEmitter<TaskEvent, AppError>;

pub struct TaskManager {
    /// What the progress sink of a submitted task points back to.
    pub(super) this: Weak<TaskManager>,
    pub(super) storage: Rc<TaskStorage>,
    pub(super) executor: Rc<dyn IBackgroundExecutor>,
    pub(super) goal_storage: Option<Rc<GoalStorage>>,
    pub(super) emitter: Rc<Emitter>,
    pub(super) abort_controllers: RefCell<HashMap<TaskId, AbortController>>,
    pub(super) checkpoint_store: RefCell<Option<Rc<TaskCheckpointStore>>>,
    /// The live orchestrator a task was submitted with, for replay. SQLite has no column for a
    /// live object, so it is remembered here for the life of the process.
    pub(super) live_orchestrators: RefCell<LinkedHashMap<TaskId, Rc<dyn IOrchestrator>>>,
    /// Tasks THIS process submitted before startup recovery ran: live, not interrupted.
    /// Recovery reads it once; `None` afterwards.
    pub(super) submitted_here: RefCell<Option<HashSet<TaskId>>>,
    pub(super) block_announcements: BlockAnnouncementHold,
    pub(super) replay_holds: ReplayHolds,
    /// The listeners added through `TaskControl`, told apart by their `Rc`.
    pub(super) control_listeners: RefCell<Vec<(&'static str, usize, u64)>>,
}

/// `redactSecrets(stripVisibleProviderArtifacts(result))`.
fn redact(result: &JsString) -> Result<JsString, Error> {
    Ok(redact_secrets_js(&strip_visible_provider_artifacts(result)).map_err(StoreError::from)?)
}

/// `sanitizeSecrets(text)`.
pub(super) fn sanitize(text: &JsString) -> Result<JsString, Error> {
    Ok(sanitize_secrets(text.clone()).map_err(StoreError::from)?)
}

impl TaskManager {
    pub fn new(
        storage: Rc<TaskStorage>,
        executor: Rc<dyn IBackgroundExecutor>,
        goal_storage: Option<Rc<GoalStorage>>,
    ) -> Rc<Self> {
        let emitter: Rc<Emitter> = Rc::new(NodeEmitter::new());
        let announcer = emitter.clone();
        Rc::new_cyclic(|this| TaskManager {
            this: this.clone(),
            storage,
            executor,
            goal_storage,
            emitter,
            abort_controllers: RefCell::default(),
            checkpoint_store: RefCell::default(),
            live_orchestrators: RefCell::default(),
            submitted_here: RefCell::new(Some(HashSet::new())),
            block_announcements: BlockAnnouncementHold::new(move |task_id, result| {
                announcer.emit(&TaskEvent::Blocked {
                    task_id: task_id.to_owned(),
                    result: result.clone(),
                })?;
                Ok(())
            }),
            replay_holds: ReplayHolds::default(),
            control_listeners: RefCell::default(),
        })
    }

    pub fn set_checkpoint_store(self: &Rc<Self>, store: Rc<TaskCheckpointStore>) {
        *self.checkpoint_store.borrow_mut() = Some(store.clone());
        let tasks: Rc<dyn TaskEvents> = self.clone();
        forget_finished_checkpoints(&tasks, store);
    }

    pub(super) fn checkpoints(&self) -> Option<Rc<TaskCheckpointStore>> {
        self.checkpoint_store.borrow().clone()
    }

    /// Takes the task's controller and aborts it.
    pub(super) fn abort(&self, task_id: &str) {
        let controller = self.abort_controllers.borrow_mut().remove(task_id);
        if let Some(controller) = controller {
            controller.abort(AbortReason::Aborted);
        }
    }

    fn forget_controller(&self, task_id: &str) {
        let controller = self.abort_controllers.borrow_mut().remove(task_id);
        drop(controller);
    }

    /// Cancel a task. `Superseded` marks a cancel made only to resubmit the same work as this
    /// task's child; every other cancel is a deliberate stop that retires the whole lineage.
    pub fn cancel(&self, task_id: &str, reason: Option<TaskCancelReason>) -> Result<bool, Error> {
        let Some(task) = self.storage.load(task_id)? else {
            return Ok(false);
        };
        // A BLOCKED task is not finished: it is parked, waiting for a continuation that will
        // revive it, so cancelling it is how a deliberate stop is expressed.
        let retirable =
            ACTIVE_STATUSES.contains(&task.status) || task.status == TaskStatus::Blocked;
        if !retirable {
            // ...EXCEPT a deliberate stop on a task the campaign had superseded, or one
            // cancelled with no reason at all: only its reason is upgraded.
            if task.status == TaskStatus::Cancelled
                && task.cancel_reason != Some(TaskCancelReason::User)
                && reason == Some(TaskCancelReason::User)
            {
                self.storage
                    .mark_cancelled(task_id, Some(TaskCancelReason::User))?;
                self.emit(&TaskEvent::Cancelled {
                    task_id: task_id.to_owned(),
                })?;
                log(
                    Level::Info,
                    "A finished task was cancelled deliberately — the stop is recorded",
                    [("taskId", task_id.into())],
                );
                return Ok(true);
            }
            return Ok(false);
        }

        self.abort(task_id);

        // A paused task holds its conversation lock, and only resume releases it.
        if task.status == TaskStatus::Paused {
            self.executor
                .resume_conversation(&get_task_conversation_key(
                    &task.chat_id,
                    &task.channel_type,
                    task.conversation_id.as_deref(),
                ))?;
        }

        self.storage.mark_cancelled(task_id, reason)?;
        self.emit(&TaskEvent::Cancelled {
            task_id: task_id.to_owned(),
        })?;
        let mut meta = sb_log::logger::Meta::new();
        meta.insert("taskId", task_id);
        if let Some(reason) = reason {
            meta.insert("reason", reason.as_str());
        }
        crate::js::log_meta(Level::Info, "Task cancelled", meta);
        Ok(true)
    }

    pub fn cancel_goal_root(
        &self,
        goal_root_id: &str,
        reason: Option<TaskCancelReason>,
    ) -> Result<bool, Error> {
        match self.storage.find_latest_by_goal_root(goal_root_id)? {
            Some(task) => self.cancel(&task.id, reason),
            None => Ok(false),
        }
    }

    /// Pause a running task: it is stopped in the executor, its state kept for a resume.
    pub fn pause_task(&self, task_id: &str) -> Result<bool, Error> {
        let task = self.storage.load(task_id)?;
        let Some(task) = task.filter(|task| task.status == TaskStatus::Executing) else {
            return Ok(false);
        };

        self.abort(task_id);

        let conversation_key = get_task_conversation_key(
            &task.chat_id,
            &task.channel_type,
            task.conversation_id.as_deref(),
        );
        self.executor.pause_conversation(&conversation_key)?;
        self.storage.update_status(task_id, TaskStatus::Paused)?;
        self.emit(&TaskEvent::Paused {
            task_id: task_id.to_owned(),
        })?;

        if let Some(store) = self.checkpoints() {
            // MERGED with the rolling checkpoint under the same task id (the save upserts).
            let existing = store.load_by_task_id_sync(&task_id.into()).ok().flatten();
            let touched = existing
                .as_ref()
                .and_then(|cp| cp.as_object().get("touchedFiles"))
                .filter(|v| !matches!(v, sb_js::json::Value::Null | sb_js::json::Value::Undefined))
                .cloned();
            let mut cp = existing.unwrap_or_else(Checkpoint::default);
            cp.set("taskId", task_id)
                .set("chatId", task.chat_id.as_str())
                .set("timestamp", date_now())
                .set("stage", CheckpointStage::ManualPause.as_str())
                .set("lastUserMessage", task.prompt.clone())
                .set(
                    "touchedFiles",
                    touched.unwrap_or_else(|| sb_js::json::Value::Array(Vec::new())),
                )
                .set(
                    "userId",
                    task.user_id
                        .as_deref()
                        .map_or(sb_js::json::Value::Undefined, Into::into),
                )
                .set("channelType", task.channel_type.as_str());
            if let Some(id) = task.conversation_id.as_deref().filter(|id| !id.is_empty()) {
                cp.set("conversationId", id);
            }
            let saved = store.save(&cp);
            let task_id = task_id.to_owned();
            detach("TaskManager.pauseTask", async move {
                if let Err(error) = start(saved).await {
                    log(
                        Level::Warn,
                        "Pause checkpoint could not be saved",
                        [
                            ("taskId", task_id.as_str().into()),
                            ("error", error.message().into()),
                        ],
                    );
                }
                Ok::<(), Thrown>(())
            });
        }

        log(Level::Info, "Task paused", [("taskId", task_id.into())]);
        Ok(true)
    }

    /// Persist the mechanical test verdict derived from a run's tool evidence.
    pub fn set_verification(&self, task_id: &str, verdict: &TaskTestVerdict) {
        // Verdict carriage is best-effort; the run outcome stands.
        if let Ok(json) = stringify(&test_verdict_value(verdict)) {
            let _ = self
                .storage
                .set_verification(task_id, &json.as_str().into());
        }
    }

    /// Mark a task as completed with its result.
    pub fn complete(&self, task_id: &str, result: &JsString) -> Result<(), Error> {
        // A TERMINAL STATE IS NOT OVERWRITTEN.
        if let Some(current) = self.storage.load(task_id)?
            && TERMINAL_STATUSES.contains(&current.status)
        {
            log(
                Level::Info,
                "Task completion ignored — the task is already settled",
                [
                    ("taskId", task_id.into()),
                    ("status", current.status.as_str().into()),
                ],
            );
            return Ok(());
        }
        // Redact without the display cap: this is the stored final answer (SEC-3).
        let redacted = redact(result)?;
        let sanitized = self.storage.update_result(task_id, &redacted)?;
        self.forget_controller(task_id);
        let orchestrator = self.live_orchestrators.borrow_mut().remove(task_id);
        drop(orchestrator); // a completed task is never replayed
        let length = sanitized.len();
        self.emit_terminal(&TaskEvent::Completed {
            task_id: task_id.to_owned(),
            result: sanitized,
        });
        log(
            Level::Info,
            "Task completed",
            [
                ("taskId", task_id.into()),
                ("resultLength", (length as f64).into()),
            ],
        );
        Ok(())
    }

    /// Mark a task as failed with an error.
    pub fn fail(&self, task_id: &str, error: &JsString) -> Result<(), Error> {
        let sanitized = sanitize(error)?;
        self.storage.update_error(task_id, &sanitized)?;
        self.forget_controller(task_id);
        self.emit_terminal(&TaskEvent::Failed {
            task_id: task_id.to_owned(),
            error: sanitized.clone(),
        });
        log(
            Level::Error,
            "Task failed",
            [("taskId", task_id.into()), ("error", sanitized.into())],
        );
        Ok(())
    }

    /// Mark a task as blocked with a checkpoint summary.
    pub fn block(&self, task_id: &str, result: &JsString) -> Result<(), Error> {
        let sanitized = redact(result)?;
        if !self.storage.update_blocked(task_id, &sanitized)? {
            return Ok(()); // cancelled
        }
        self.forget_controller(task_id);
        self.block_announcements
            .announce(task_id, &sanitized, AnnouncementKind::Block)?;
        log(
            Level::Warn,
            "Task blocked",
            [
                ("taskId", task_id.into()),
                ("resultLength", (sanitized.len() as f64).into()),
            ],
        );
        Ok(())
    }

    /// A replay by hand takes a blocked task over: set aside as /retry does, no failure
    /// announced.
    pub fn set_aside_blocked(&self, task_id: &str) -> Result<(), Error> {
        if self.storage.load(task_id)?.map(|task| task.status) != Some(TaskStatus::Blocked) {
            return Ok(());
        }
        self.storage
            .update_error(task_id, &SUPERSEDED_BY_RETRY.into())?;
        self.emit(&TaskEvent::Status {
            task_id: task_id.to_owned(),
            status: TaskStatus::Failed,
        })
    }

    /// Update task status.
    pub fn update_status(&self, task_id: &str, status: TaskStatus) -> Result<(), Error> {
        if let Some(task) = self.storage.load(task_id)?
            && TERMINAL_STATUSES.contains(&task.status)
        {
            return Ok(());
        }
        self.storage.update_status(task_id, status)?;
        self.emit(&TaskEvent::Status {
            task_id: task_id.to_owned(),
            status,
        })
    }
}
