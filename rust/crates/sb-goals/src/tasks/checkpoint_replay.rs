//! `tasks/checkpoint-replay.ts`: replaying a checkpoint by hand (`/retry`, `/continue`, a plain
//! "continue"): what the chat is told, and whether the replay may run at all.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::rc::Rc;

use sb_contracts::tasks::types::{ACTIVE_STATUSES, Task, TaskCancelReason, TaskId, TaskStatus};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_log::get_logger_safe;
use sb_log::logger::Meta;
use sb_records::checkpoint_store::{Checkpoint, TaskCheckpointStore};
use sb_rt::{Thrown, ambient_of, detach, start, with_ambient, yield_now};
use sb_sqlite::DbError;

/// The rows a replay by hand holds while it runs, counted per task manager. In memory on
/// purpose: a process that dies mid-replay leaves the row blocked, and the restart re-arm takes
/// it up again.
#[derive(Debug, Default)]
pub struct ReplayHolds(RefCell<HashMap<TaskId, u32>>);

/// The task reads a replay needs. All but the holds are optional in the original: a runtime
/// without them replays as before.
pub trait ReplayTasks {
    fn replay_holds(&self) -> &ReplayHolds;

    fn get_status(&self, _task_id: &str) -> Option<Task> {
        None
    }

    fn find_lineage_root_id(&self, _task_id: &str) -> Option<TaskId> {
        None
    }

    fn find_latest_lineage_task(&self, _root_id: &str) -> Option<Task> {
        None
    }

    /// [`Self::get_status`] for a manager whose reads can fail.
    fn try_get_status(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        Ok(self.get_status(task_id))
    }

    fn try_find_lineage_root_id(&self, task_id: &str) -> Result<Option<TaskId>, AppError> {
        Ok(self.find_lineage_root_id(task_id))
    }

    fn try_find_latest_lineage_task(&self, root_id: &str) -> Result<Option<Task>, AppError> {
        Ok(self.find_latest_lineage_task(root_id))
    }

    fn set_aside_blocked(&self, _task_id: &str) -> Result<(), AppError> {
        Ok(())
    }
}

/// Hears the id of a finished task; what it throws reaches the emitter.
pub type TaskEventListener = dyn Fn(&str) -> Result<(), AppError>;

/// A task manager that says when a task finishes.
pub trait TaskEvents: ReplayTasks {
    fn on(&self, event: &'static str, listener: Box<dyn Fn(&str)>);

    /// [`Self::on`] for an emitter that hears what a listener throws.
    fn try_on(&self, event: &'static str, listener: Box<TaskEventListener>) {
        self.on(
            event,
            Box::new(move |task_id| {
                let _ = listener(task_id);
            }),
        );
    }
}

/// The checkpoint store as a replay calls it. Every method does its work at the call.
pub trait CheckpointStore {
    fn load_latest(
        &self,
        chat_id: &JsString,
        user_id: Option<&JsString>,
    ) -> LocalFuture<'static, Result<Option<Checkpoint>, AppError>>;

    fn clear(&self, task_id: &JsString) -> LocalFuture<'static, Result<(), AppError>>;

    fn clear_run(&self, task_id: &str) -> LocalFuture<'static, Result<(), AppError>>;
}

fn db_error(error: DbError) -> AppError {
    AppError {
        name: error.name().to_owned(),
        code: error.code().map(str::to_owned),
        ..AppError::new(error.message())
    }
}

/// The outcome of a call that is already made, as a future.
fn made<T: 'static>(
    call: std::future::Ready<Result<T, DbError>>,
) -> LocalFuture<'static, Result<T, AppError>> {
    Box::pin(async move { call.await.map_err(db_error) })
}

impl CheckpointStore for TaskCheckpointStore {
    fn load_latest(
        &self,
        chat_id: &JsString,
        user_id: Option<&JsString>,
    ) -> LocalFuture<'static, Result<Option<Checkpoint>, AppError>> {
        made(TaskCheckpointStore::load_latest(self, chat_id, user_id))
    }

    fn clear(&self, task_id: &JsString) -> LocalFuture<'static, Result<(), AppError>> {
        made(TaskCheckpointStore::clear(self, task_id))
    }

    fn clear_run(&self, task_id: &str) -> LocalFuture<'static, Result<(), AppError>> {
        made(TaskCheckpointStore::clear_run(self, &task_id.into()))
    }
}

/// The newest attempt of the task a run id belongs to; `None` for a run no task row backs.
pub fn latest_attempt(tasks: &dyn ReplayTasks, run_id: &str) -> Option<Task> {
    try_latest_attempt(tasks, run_id).unwrap_or_default()
}

/// [`latest_attempt`], saying which read failed.
pub fn try_latest_attempt(tasks: &dyn ReplayTasks, run_id: &str) -> Result<Option<Task>, AppError> {
    // A supervised step checkpoints as `<taskId>:<nodeId>`.
    let owner = run_id.split(':').next().unwrap_or_default();
    let Some(row) = tasks.try_get_status(owner)? else {
        return Ok(None);
    };
    let root = tasks
        .try_find_lineage_root_id(owner)?
        .unwrap_or_else(|| owner.to_owned());
    Ok(Some(
        tasks.try_find_latest_lineage_task(&root)?.unwrap_or(row),
    ))
}

fn task_id_of(cp: &Checkpoint) -> JsString {
    cp.task_id().cloned().unwrap_or_default()
}

/// The newest checkpoint of the chat that still has work behind it. A row whose task has since
/// completed or been cancelled is deleted on the way.
pub async fn replayable_checkpoint(
    store: Rc<dyn CheckpointStore>,
    tasks: Rc<dyn ReplayTasks>,
    chat_id: JsString,
    user_id: Option<JsString>,
) -> Result<Option<Checkpoint>, AppError> {
    // An empty user id is no user id.
    let user_id = user_id.filter(|u| !u.is_empty());
    loop {
        let Some(cp) = start(store.load_latest(&chat_id, user_id.as_ref())).await? else {
            return Ok(None);
        };
        let task_id = task_id_of(&cp);
        let status = try_latest_attempt(&*tasks, &task_id.to_string_lossy())?.map(|t| t.status);
        if !matches!(status, Some(TaskStatus::Completed | TaskStatus::Cancelled)) {
            return Ok(Some(cp));
        }
        start(store.clear(&task_id)).await?;
    }
}

fn warn(message: &str, meta: Meta) {
    // A log call never fails its caller.
    let _ = get_logger_safe().warn(message, Some(meta));
}

/// `String(error)`.
fn error_text(error: &AppError) -> String {
    match (error.name.is_empty(), error.message.is_empty()) {
        (true, _) => error.message.clone(),
        (false, true) => error.name.clone(),
        (false, false) => format!("{}: {}", error.name, error.message),
    }
}

/// Deletes a task's checkpoints, and its earlier attempts', when it completes or is cancelled.
/// A cancel that only hands the work to a resubmission keeps them.
pub fn forget_finished_checkpoints(tasks: &Rc<dyn TaskEvents>, store: Rc<dyn CheckpointStore>) {
    // The manager keeps the listeners, so they do not keep it.
    let weak = Rc::downgrade(tasks);
    let forget: Rc<TaskEventListener> = Rc::new(move |task_id: &str| {
        let mut seen = HashSet::new();
        let mut id = Some(task_id.to_owned());
        while let Some(current) = id.filter(|id| !id.is_empty() && !seen.contains(id)) {
            seen.insert(current.clone());
            let cleared = store.clear_run(&current);
            let task_id = task_id.to_owned();
            detach("forget_finished_checkpoints", async move {
                if let Err(error) = start(cleared).await {
                    let mut meta = Meta::new();
                    meta.insert("taskId", task_id);
                    meta.insert("error", error_text(&error));
                    warn("Checkpoint of a finished task could not be cleared", meta);
                }
                Ok::<(), Thrown>(())
            });
            let row = match weak.upgrade() {
                Some(tasks) => tasks.try_get_status(&current)?,
                None => None,
            };
            id = row.and_then(|task| task.parent_id);
        }
        Ok(())
    });
    let completed = forget.clone();
    tasks.try_on(
        "task:completed",
        Box::new(move |task_id| completed(task_id)),
    );
    let weak = Rc::downgrade(tasks);
    tasks.try_on(
        "task:cancelled",
        Box::new(move |task_id| {
            let row = match weak.upgrade() {
                Some(tasks) => tasks.try_get_status(task_id)?,
                None => None,
            };
            if row.and_then(|task| task.cancel_reason) == Some(TaskCancelReason::Superseded) {
                return Ok(());
            }
            forget(task_id)
        }),
    );
}

/// True while a replay by hand is running this task's work.
pub fn replay_in_flight(tasks: &dyn ReplayTasks, task_id: &str) -> bool {
    tasks.replay_holds().0.borrow().contains_key(task_id)
}

fn hold(tasks: &dyn ReplayTasks, task_id: &str) {
    *tasks
        .replay_holds()
        .0
        .borrow_mut()
        .entry(task_id.to_owned())
        .or_insert(0) += 1;
}

fn release(tasks: &dyn ReplayTasks, task_id: &str) {
    let mut rows = tasks.replay_holds().0.borrow_mut();
    let left = rows.get(task_id).copied().unwrap_or(1).saturating_sub(1);
    if left > 0 {
        rows.insert(task_id.to_owned(), left);
    } else {
        rows.remove(task_id);
    }
}

/// What a dispatched replay answers: `carried` settles once its run is over.
#[derive(Clone)]
pub enum ReplayStart {
    Resumed {
        carried: sb_rt::Task<Result<bool, AppError>>,
    },
    NotFound {
        reason: Option<String>,
    },
    Error {
        reason: Option<String>,
    },
}

/// Gives the hold back when dropped, unless the replay took it over.
struct Held {
    tasks: Rc<dyn ReplayTasks>,
    task_id: Option<TaskId>,
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(id) = &self.task_id {
            release(&*self.tasks, id);
        }
    }
}

/// A replay by hand takes the mission over, but only by completing it: the blocked row is held
/// while the replay runs, and set aside once the run has completed.
pub async fn replay_by_hand<F>(
    tasks: Rc<dyn ReplayTasks>,
    run_id: String,
    start_replay: impl FnOnce() -> F,
) -> Result<ReplayStart, AppError>
where
    F: Future<Output = Result<ReplayStart, AppError>> + 'static,
{
    let latest = try_latest_attempt(&*tasks, &run_id)?.map(|t| t.id);
    if let Some(id) = &latest {
        hold(&*tasks, id);
    }
    let mut held = Held {
        tasks: tasks.clone(),
        task_id: latest.clone(),
    };
    let result = start(start_replay()).await?;
    if let ReplayStart::Resumed { carried } = &result {
        held.task_id = None;
        let carried = carried.clone();
        let release_held = Held {
            tasks: tasks.clone(),
            task_id: latest.clone(),
        };
        detach("replay_by_hand", async move {
            // `.then`, `.catch`, `.finally`: a turn of the queue each.
            let set_aside = carried.await.and_then(|done| match &latest {
                Some(id) if done => tasks.set_aside_blocked(id),
                _ => Ok(()),
            });
            yield_now().await;
            if let Err(error) = set_aside {
                let mut meta = Meta::new();
                meta.insert("runId", run_id);
                meta.insert("error", error_text(&error));
                warn("Replayed task could not be set aside", meta);
            }
            yield_now().await;
            drop(release_held);
            Ok::<(), Thrown>(())
        });
    }
    Ok(result)
}

/// Whether the run a replay reported last had completed.
#[derive(Clone)]
struct ReplayOutcome(Rc<Cell<bool>>);

/// Runs a replay and answers whether the last run it reported had completed.
pub async fn observe_replay<F>(run: impl FnOnce() -> F + 'static) -> Result<bool, AppError>
where
    F: Future<Output = Result<(), AppError>> + 'static,
{
    let outcome = ReplayOutcome(Rc::default());
    start(with_ambient(outcome.clone(), async move { run().await })).await?;
    Ok(outcome.0.get())
}

/// The interactive driver says how its run ended. Outside a replay nobody asks.
pub fn note_replayed_run(completed: bool) {
    if let Some(outcome) = ambient_of::<ReplayOutcome>() {
        outcome.0.set(completed);
    }
}

/// Gives a replay that failed its checkpoint back, under the id that links it to the task row.
pub async fn restore_failed_replay<F>(
    store: Rc<dyn CheckpointStore>,
    save: impl FnOnce(Checkpoint) -> F,
    cp: Checkpoint,
    dispatched_at: f64,
) -> Result<(), AppError>
where
    F: Future<Output = Result<(), AppError>> + 'static,
{
    let chat_id = cp.text("chatId").cloned().unwrap_or_default();
    let latest = start(store.load_latest(&chat_id, cp.user_id())).await?;
    let message = |c: &Checkpoint| c.text("lastUserMessage").cloned();
    let own = latest.filter(|l| {
        l.timestamp().is_some_and(|t| t >= dispatched_at) && message(l) == message(&cp)
    });
    let task_id = task_id_of(&cp);
    // Stamped now: `loadLatest` orders by time, and the next /retry is for this one.
    let mut next = own.clone().unwrap_or_else(|| cp.clone());
    next.set(
        "taskId",
        cp.as_object().get("taskId").cloned().unwrap_or_default(),
    )
    .set("timestamp", sb_rt::date_now());
    start(save(next)).await?;
    if let Some(own) = own {
        let own_id = task_id_of(&own);
        if own_id != task_id {
            start(store.clear(&own_id)).await?;
        }
    }
    Ok(())
}

/// The attempt that is running (or parked to run, or being replayed by hand) right now, which a
/// replay would duplicate.
pub fn running_attempt(tasks: &dyn ReplayTasks, run_id: &str) -> Option<Task> {
    try_running_attempt(tasks, run_id).unwrap_or_default()
}

/// [`running_attempt`], saying which read failed.
pub fn try_running_attempt(
    tasks: &dyn ReplayTasks,
    run_id: &str,
) -> Result<Option<Task>, AppError> {
    Ok(try_latest_attempt(tasks, run_id)?.filter(|latest| {
        ACTIVE_STATUSES.contains(&latest.status) || replay_in_flight(tasks, &latest.id)
    }))
}

pub fn still_running_notice(task_id: &str, status: TaskStatus) -> String {
    // A row that is not active is only "running" while a replay by hand holds it.
    if !ACTIVE_STATUSES.contains(&status) {
        return format!(
            "Task `{task_id}` is being replayed right now — it was not started a second time. / Görev `{task_id}` şu anda yeniden çalıştırılıyor; ikinci kez başlatılmadı."
        );
    }
    format!(
        "Task `{task_id}` is {status} — it was not started a second time. /cancel {task_id} stops it; /resume {task_id} continues a paused one. / Görev `{task_id}` hâlâ sürüyor ({status}); ikinci kez başlatılmadı."
    )
}

pub fn format_checkpoint_stage(stage: &JsString) -> JsString {
    match stage.to_utf8().as_deref() {
        Some("budget_exceeded") => "Budget exceeded (bütçe aşıldı)".into(),
        Some("provider_failed") => "Provider failed (sağlayıcı hatası)".into(),
        Some("manual_pause") => "Manual pause (manuel duraklatma)".into(),
        _ => stage.clone(),
    }
}

/// An orchestrator resume failure in words a person can act on; an unknown reason is not shown.
pub fn describe_resume_failure(reason: Option<&str>) -> &'static str {
    match reason {
        Some("resume_in_flight") => {
            "Another resume is already in progress — please wait a moment. / Başka bir devam işlemi sürüyor — lütfen biraz bekleyin."
        }
        Some("not_found") => {
            "No pending checkpoint found. Use /tasks to see recent activity. / Bekleyen checkpoint bulunamadı. Son aktivite için /tasks kullanın."
        }
        Some("chat_mismatch") => {
            "Checkpoint belongs to a different chat. / Checkpoint farklı bir sohbete ait."
        }
        Some("user_mismatch") => {
            "Checkpoint belongs to a different user. / Checkpoint farklı bir kullanıcıya ait."
        }
        Some("empty_last_user_message") => {
            "Checkpoint has no message to replay. / Checkpoint tekrar oynatılacak bir mesaj içermiyor."
        }
        Some("no_store") => {
            "Checkpoint store is not available in this runtime. / Bu çalışma sürecinde checkpoint deposu etkin değil."
        }
        None | Some("") => {
            "Failed to resume checkpoint (unknown reason). / Checkpoint devam ettirilemedi (bilinmeyen sebep)."
        }
        Some(_) => {
            "Failed to resume checkpoint. Please try again. / Checkpoint devam ettirilemedi. Lütfen tekrar deneyin."
        }
    }
}

/// `s.slice(0, max - 3)` with `...`, when `s` is longer than `max`.
pub fn truncate(s: &JsString, max: f64) -> JsString {
    if s.is_empty() {
        return JsString::new();
    }
    if s.len() as f64 <= max {
        return s.clone();
    }
    let end = max - 3.0;
    let end = if end.is_nan() { 0.0 } else { end.trunc() };
    let mut out = s.slice(0, Some(end as i64));
    out.push_str("...");
    out
}
