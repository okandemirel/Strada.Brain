//! What the campaign asks of the task manager.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::tasks::types::{Task, TaskCancelReason, TaskStatus};
use sb_js::JsString;
use sb_tasks::tasks::task_manager::{SubmitOptions, TaskEvent, TaskManager};

/// What one of the four settlement events carries: the task id and, but for a cancel, the
/// result, error or reason.
pub type SettleListener = Box<dyn Fn(&str, &JsString) -> Result<(), AppError>>;

/// The calls of `TaskManager` this crate makes, each throwing where the original can.
pub trait CampaignTasks {
    fn submit(
        &self,
        chat_id: &str,
        channel_type: &str,
        prompt: &JsString,
        options: SubmitOptions,
    ) -> Result<Task, AppError>;
    fn get_status(&self, task_id: &str) -> Result<Option<Task>, AppError>;
    fn find_latest_lineage_task(&self, task_id: &str) -> Result<Option<Task>, AppError>;
    fn find_lineage_root_id(&self, task_id: &str) -> Result<Option<String>, AppError>;
    fn is_in_lineage(&self, root_id: &str, task_id: &str) -> Result<bool, AppError>;
    fn lineage_has_deliberate_stop(&self, task_id: &str) -> Result<bool, AppError>;
    fn list_live_in_lineage(&self, task_id: &str) -> Result<Vec<Task>, AppError>;
    fn list_tasks(&self, chat_id: &str, limit: f64) -> Result<Vec<Task>, AppError>;
    fn cancel(&self, task_id: &str, reason: Option<TaskCancelReason>) -> Result<bool, AppError>;
    fn resume_task(&self, task_id: &str) -> Result<Option<Task>, AppError>;
    fn retry_task(&self, task_id: &str) -> Result<Option<Task>, AppError>;
    fn prior_progress_summary(&self, task_id: &str) -> Result<JsString, AppError>;
    /// `on(event, listener)`; the id is what `off` takes.
    fn on(&self, event: &'static str, listener: SettleListener) -> u64;
    fn off(&self, event: &'static str, id: u64);
}

fn thrown(error: sb_tasks::Error) -> AppError {
    error.into_app()
}

impl CampaignTasks for TaskManager {
    fn submit(
        &self,
        chat_id: &str,
        channel_type: &str,
        prompt: &JsString,
        options: SubmitOptions,
    ) -> Result<Task, AppError> {
        TaskManager::submit(self, chat_id, channel_type, prompt, options).map_err(thrown)
    }

    fn get_status(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        TaskManager::get_status(self, task_id).map_err(thrown)
    }

    fn find_latest_lineage_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        TaskManager::find_latest_lineage_task(self, task_id).map_err(thrown)
    }

    fn find_lineage_root_id(&self, task_id: &str) -> Result<Option<String>, AppError> {
        TaskManager::find_lineage_root_id(self, task_id).map_err(thrown)
    }

    fn is_in_lineage(&self, root_id: &str, task_id: &str) -> Result<bool, AppError> {
        TaskManager::is_in_lineage(self, root_id, task_id).map_err(thrown)
    }

    fn lineage_has_deliberate_stop(&self, task_id: &str) -> Result<bool, AppError> {
        TaskManager::lineage_has_deliberate_stop(self, task_id).map_err(thrown)
    }

    fn list_live_in_lineage(&self, task_id: &str) -> Result<Vec<Task>, AppError> {
        Ok(TaskManager::list_live_in_lineage(self, task_id))
    }

    fn list_tasks(&self, chat_id: &str, limit: f64) -> Result<Vec<Task>, AppError> {
        TaskManager::list_tasks(self, chat_id, Some(limit)).map_err(thrown)
    }

    fn cancel(&self, task_id: &str, reason: Option<TaskCancelReason>) -> Result<bool, AppError> {
        TaskManager::cancel(self, task_id, reason).map_err(thrown)
    }

    fn resume_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        TaskManager::resume_task(self, task_id).map_err(thrown)
    }

    fn retry_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        TaskManager::retry_task(self, task_id).map_err(thrown)
    }

    fn prior_progress_summary(&self, task_id: &str) -> Result<JsString, AppError> {
        Ok(TaskManager::prior_progress_summary(self, task_id))
    }

    fn on(&self, event: &'static str, listener: SettleListener) -> u64 {
        TaskManager::on(self, event, move |e| {
            let none = JsString::new();
            let payload = match e {
                TaskEvent::Completed { result, .. } | TaskEvent::Blocked { result, .. } => result,
                TaskEvent::Failed { error, .. } => error,
                _ => &none,
            };
            listener(e.task_id(), payload)
        })
    }

    fn off(&self, event: &'static str, id: u64) {
        TaskManager::off(self, event, id);
    }
}

/// The settlement events `attachEvents` listens for, with the status each stands for.
pub(crate) const SETTLE_EVENTS: [(&str, TaskStatus); 4] = [
    ("task:completed", TaskStatus::Completed),
    ("task:failed", TaskStatus::Failed),
    ("task:blocked", TaskStatus::Blocked),
    ("task:cancelled", TaskStatus::Cancelled),
];

/// The task manager as the campaign holds it.
pub type Tasks = Rc<dyn CampaignTasks>;
