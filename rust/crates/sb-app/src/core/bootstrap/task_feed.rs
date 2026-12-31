//! The task manager as the dashboard's bridges take it: its events under their own names, and
//! the actions of the monitor's buttons.

use std::rc::{Rc, Weak};

use sb_contracts::AppError;
use sb_contracts::dashboard::task_feed::{TaskFeed, TaskManagerEvent, TaskRecovery, TaskScope};
use sb_contracts::tasks::types::TaskCancelReason;
use sb_rt::{NodeEmitter, Thrown};
use sb_tasks::tasks::task_manager::{TaskEvent, TaskManager};

pub struct ManagerFeed {
    manager: Rc<TaskManager>,
    events: NodeEmitter<TaskManagerEvent, Thrown>,
}

/// The events the bridges listen for.
const FORWARDED: [&str; 6] = [
    "task:created",
    "task:progress",
    "task:completed",
    "task:failed",
    "task:blocked",
    "task:cancelled",
];

fn typed(event: &TaskEvent) -> Option<TaskManagerEvent> {
    Some(match event {
        TaskEvent::Created(task) => TaskManagerEvent::Created {
            id: task.id.to_string(),
            chat_id: Some(task.chat_id.clone()),
            user_id: task.user_id.clone(),
            title: Some(task.title.clone()),
            prompt: Some(task.prompt.clone()),
        },
        TaskEvent::Progress { task_id, message } => TaskManagerEvent::Progress {
            task_id: task_id.clone(),
            message: message.clone(),
        },
        TaskEvent::Completed { task_id, .. } => TaskManagerEvent::Completed {
            task_id: task_id.clone(),
        },
        TaskEvent::Failed { task_id, error } => TaskManagerEvent::Failed {
            task_id: task_id.clone(),
            error: error.clone(),
        },
        TaskEvent::Blocked { task_id, result } => TaskManagerEvent::Blocked {
            task_id: task_id.clone(),
            checkpoint: result.clone(),
        },
        TaskEvent::Cancelled { task_id } => TaskManagerEvent::Cancelled {
            task_id: task_id.clone(),
        },
        TaskEvent::Paused { .. } | TaskEvent::Status { .. } => return None,
    })
}

impl ManagerFeed {
    /// Listens to the manager from this call on.
    pub fn new(manager: Rc<TaskManager>) -> Rc<Self> {
        let feed = Rc::new(Self {
            manager,
            events: NodeEmitter::new(),
        });
        for name in FORWARDED {
            let weak: Weak<Self> = Rc::downgrade(&feed);
            feed.manager.on(name, move |event| {
                let (Some(feed), Some(event)) = (weak.upgrade(), typed(event)) else {
                    return Ok(());
                };
                feed.events
                    .emit(&event)
                    .map(drop)
                    .map_err(|thrown| AppError::new(thrown.0))
            });
        }
        feed
    }
}

impl TaskFeed for ManagerFeed {
    fn events(&self) -> &NodeEmitter<TaskManagerEvent, Thrown> {
        &self.events
    }

    fn get_status(&self, task_id: &str) -> Result<Option<TaskScope>, AppError> {
        Ok(self
            .manager
            .get_status(task_id)
            .map_err(sb_tasks::Error::into_app)?
            .map(|task| TaskScope {
                chat_id: task.chat_id,
                user_id: task.user_id,
            }))
    }
}

impl TaskRecovery for ManagerFeed {
    fn retry_task(&self, task_id: &str) -> Result<bool, AppError> {
        self.manager
            .retry_task(task_id)
            .map(|task| task.is_some())
            .map_err(sb_tasks::Error::into_app)
    }

    fn retry_goal_root(&self, root_id: &str, node_id: Option<&str>) -> Result<bool, AppError> {
        self.manager
            .retry_goal_root(root_id, node_id)
            .map(|task| task.is_some())
            .map_err(sb_tasks::Error::into_app)
    }

    fn resume_task(&self, task_id: &str) -> Result<bool, AppError> {
        self.manager
            .resume_task(task_id)
            .map(|task| task.is_some())
            .map_err(sb_tasks::Error::into_app)
    }

    fn resume_goal_root(&self, root_id: &str) -> Result<bool, AppError> {
        self.manager
            .resume_goal_root(root_id)
            .map(|task| task.is_some())
            .map_err(sb_tasks::Error::into_app)
    }

    fn cancel(&self, task_id: &str, reason: TaskCancelReason) -> Result<bool, AppError> {
        self.manager
            .cancel(task_id, Some(reason))
            .map_err(sb_tasks::Error::into_app)
    }

    fn cancel_goal_root(&self, root_id: &str, reason: TaskCancelReason) -> Result<bool, AppError> {
        self.manager
            .cancel_goal_root(root_id, Some(reason))
            .map_err(sb_tasks::Error::into_app)
    }
}
