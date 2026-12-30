//! What the dashboard's bridges take from `TaskManager` (`tasks/task-manager.ts`).

use sb_js::JsString;
use sb_rt::{Event, NodeEmitter, Thrown};

use crate::AppError;
use crate::tasks::types::{TaskCancelReason, TaskProgressUpdate};

/// The members of a task that say whose request it is.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskScope {
    pub chat_id: String,
    pub user_id: Option<String>,
}

/// The lifecycle events a `TaskManager` emits, each under its own name.
#[derive(Clone, Debug)]
pub enum TaskManagerEvent {
    /// `task:created`, with the members of the task.
    Created {
        id: String,
        chat_id: Option<String>,
        user_id: Option<String>,
        title: Option<JsString>,
        prompt: Option<JsString>,
    },
    Progress {
        task_id: String,
        message: TaskProgressUpdate,
    },
    Completed {
        task_id: String,
    },
    Failed {
        task_id: String,
        error: JsString,
    },
    Blocked {
        task_id: String,
        checkpoint: JsString,
    },
    Cancelled {
        task_id: String,
    },
}

impl Event for TaskManagerEvent {
    fn name(&self) -> &'static str {
        match self {
            Self::Created { .. } => "task:created",
            Self::Progress { .. } => "task:progress",
            Self::Completed { .. } => "task:completed",
            Self::Failed { .. } => "task:failed",
            Self::Blocked { .. } => "task:blocked",
            Self::Cancelled { .. } => "task:cancelled",
        }
    }
}

/// The task manager as an emitter.
pub trait TaskFeed {
    fn events(&self) -> &NodeEmitter<TaskManagerEvent, Thrown>;
    /// `getStatus?.(taskId)`: nothing where the manager has no such method.
    fn get_status(&self, task_id: &str) -> Result<Option<TaskScope>, AppError> {
        let _ = task_id;
        Ok(None)
    }
}

/// The task manager's actions of the monitor's buttons. `true` where the original's call gives
/// a task (or `true`).
pub trait TaskRecovery {
    fn retry_task(&self, task_id: &str) -> Result<bool, AppError>;
    fn retry_goal_root(&self, root_id: &str, node_id: Option<&str>) -> Result<bool, AppError>;
    fn resume_task(&self, task_id: &str) -> Result<bool, AppError>;
    fn resume_goal_root(&self, root_id: &str) -> Result<bool, AppError>;
    fn cancel(&self, task_id: &str, reason: TaskCancelReason) -> Result<bool, AppError>;
    fn cancel_goal_root(&self, root_id: &str, reason: TaskCancelReason) -> Result<bool, AppError>;
}
