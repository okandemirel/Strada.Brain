//! What the manager emits, and the clock of a task.

use sb_contracts::AppError;
use sb_contracts::tasks::types::{Task, TaskProgressUpdate, TaskStatus};
use sb_js::JsString;
use sb_rt::Event;

use super::lifecycle::TaskManager;
use crate::Error;
use crate::js::{Level, cat, log, trimmed, units};
use crate::tasks::block_announcement::AnnouncementKind;

/// One event of the manager; the name is the original's.
#[derive(Clone)]
pub enum TaskEvent {
    Created(Box<Task>),
    Progress {
        task_id: String,
        message: TaskProgressUpdate,
    },
    Completed {
        task_id: String,
        result: JsString,
    },
    Failed {
        task_id: String,
        error: JsString,
    },
    Blocked {
        task_id: String,
        result: JsString,
    },
    Cancelled {
        task_id: String,
    },
    Paused {
        task_id: String,
    },
    Status {
        task_id: String,
        status: TaskStatus,
    },
}

impl TaskEvent {
    /// The id of the task the event is about.
    pub fn task_id(&self) -> &str {
        match self {
            Self::Created(task) => &task.id,
            Self::Progress { task_id, .. }
            | Self::Completed { task_id, .. }
            | Self::Failed { task_id, .. }
            | Self::Blocked { task_id, .. }
            | Self::Cancelled { task_id }
            | Self::Paused { task_id }
            | Self::Status { task_id, .. } => task_id,
        }
    }
}

impl Event for TaskEvent {
    fn name(&self) -> &'static str {
        match self {
            Self::Created(_) => "task:created",
            Self::Progress { .. } => "task:progress",
            Self::Completed { .. } => "task:completed",
            Self::Failed { .. } => "task:failed",
            Self::Blocked { .. } => "task:blocked",
            Self::Cancelled { .. } => "task:cancelled",
            Self::Paused { .. } => "task:paused",
            Self::Status { .. } => "task:status",
        }
    }
}

/// A listener of the manager's events; an `Err` is what it threw.
pub type TaskEventListener = dyn Fn(&TaskEvent) -> Result<(), AppError>;

impl TaskManager {
    /// `on(event, listener)`; the id is what `off` takes.
    pub fn on(
        &self,
        event: &'static str,
        listener: impl Fn(&TaskEvent) -> Result<(), AppError> + 'static,
    ) -> u64 {
        self.emitter.on(event, listener)
    }

    /// `once(event, listener)`.
    pub fn once(
        &self,
        event: &'static str,
        listener: impl Fn(&TaskEvent) -> Result<(), AppError> + 'static,
    ) -> u64 {
        self.emitter.once(event, listener)
    }

    pub fn off(&self, event: &str, id: u64) {
        self.emitter.off(event, id);
    }

    pub fn listener_count(&self, event: &str) -> usize {
        self.emitter.listener_count(event)
    }

    /// `emit(...)`: what a listener throws leaves the caller, and the listeners after it are not
    /// called.
    pub(super) fn emit(&self, event: &TaskEvent) -> Result<(), Error> {
        self.emitter.emit(event)?;
        Ok(())
    }

    /// Bump the task's liveness clock (updated_at) without recording progress.
    pub fn touch(&self, task_id: &str) -> Result<(), Error> {
        Ok(self.storage.touch(task_id)?)
    }

    /// Add a progress entry to a task.
    pub fn add_progress(&self, task_id: &str, message: &TaskProgressUpdate) -> Result<(), Error> {
        let signal = sb_goals::tasks::progress_signals::to_task_progress_signal(message);
        let summary = signal
            .user_summary
            .as_ref()
            .map(trimmed)
            .filter(|summary| !summary.is_empty())
            .unwrap_or_else(|| {
                sb_goals::tasks::progress_signals::get_task_progress_message(message)
            });
        self.storage.add_progress(task_id, &summary)?;
        self.emit(&TaskEvent::Progress {
            task_id: task_id.to_owned(),
            message: message.clone(),
        })
    }

    /// A terminal event, so one bad listener cannot silence the others.
    pub(super) fn emit_terminal(&self, event: &TaskEvent) {
        self.emitter.emit_each(event, |error| {
            log(
                Level::Error,
                "A task listener threw; the other listeners still ran",
                [
                    ("event", event.name().into()),
                    ("error", error.message.into()),
                ],
            );
        });
    }

    /// Runs `f` (a block plus its notice) and announces the block once.
    pub fn announce_blocked_once<T, E: From<Error>>(
        &self,
        task_id: &str,
        f: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        self.block_announcements.once(task_id, f)
    }

    /// Append a visibility notice to an already-blocked task and re-announce it.
    pub fn append_task_notice(&self, task_id: &str, notice: &JsString) -> Result<(), Error> {
        let Some(task) = self.storage.load(task_id)? else {
            return Ok(());
        };
        let existing = task.result.as_ref().map(trimmed).unwrap_or_default();
        let gap = units(if existing.is_empty() { "" } else { "\n\n" });
        let sanitized = super::lifecycle::sanitize(notice)?;
        let combined = cat(&[existing.units(), &gap, sanitized.units()]);
        if !self.storage.update_blocked(task_id, &combined)? {
            return Ok(());
        }
        self.block_announcements
            .announce(task_id, &combined, AnnouncementKind::Notice)?;
        log(
            Level::Info,
            "Task notice appended",
            [
                ("taskId", task_id.into()),
                ("noticeLength", (notice.len() as f64).into()),
            ],
        );
        Ok(())
    }
}
