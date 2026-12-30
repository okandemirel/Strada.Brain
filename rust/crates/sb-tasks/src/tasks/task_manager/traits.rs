//! The manager behind the traits its collaborators know it by.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::UserContent;
use sb_contracts::tasks::types::{SupervisorMode, Task, TaskWorkspacePolicy};
use sb_contracts::traits::{
    TaskControl, TaskControlSubmitOptions, TaskControlSubmitOptionsSupervisorMode,
    TaskControlSubmitOptionsUserContent, TaskListener,
};
use sb_goals::tasks::checkpoint_replay::{ReplayHolds, ReplayTasks, TaskEventListener, TaskEvents};
use sb_js::JsString;

use super::lifecycle::TaskManager;
use super::submission::SubmitOptions;
use crate::Error;
use crate::js::{Level, log};
use crate::tasks::lineage_state::{Row, RowReader};
use crate::tasks::provider_bench_notice::BenchTasks;

fn options_of(options: TaskControlSubmitOptions) -> SubmitOptions {
    SubmitOptions {
        origin: options.origin,
        trigger_name: options.trigger_name,
        workspace_policy: options
            .workspace_policy
            .filter(|policy| policy == TaskWorkspacePolicy::None.as_str())
            .map(|_| TaskWorkspacePolicy::None),
        supervisor_mode: options.supervisor_mode.map(|mode| match mode {
            TaskControlSubmitOptionsSupervisorMode::Auto => SupervisorMode::Auto,
            TaskControlSubmitOptionsSupervisorMode::Off => SupervisorMode::Off,
        }),
        goal_tree: options.goal_tree,
        force_shared_planning: options.force_shared_planning,
        user_content: options.user_content.map(|content| match content {
            TaskControlSubmitOptionsUserContent::V0(text) => {
                UserContent::Text(text.as_str().into())
            }
            TaskControlSubmitOptionsUserContent::Array(blocks) => UserContent::Blocks(*blocks),
        }),
        attachments: options.attachments,
        orchestrator: options.orchestrator,
        conversation_id: options.conversation_id,
        user_id: options.user_id,
        parent_id: options.parent_id,
        goal_root_id: options.goal_root_id,
        agent_id: options.agent_id,
        campaign_id: options.campaign_id,
    }
}

#[async_trait::async_trait(?Send)]
impl TaskControl for TaskManager {
    fn submit(
        &self,
        chat_id: String,
        channel_type: String,
        prompt: String,
        options: Option<TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        self.submit_text(chat_id, channel_type, prompt.into(), options)
    }

    fn submit_text(
        &self,
        chat_id: String,
        channel_type: String,
        prompt: JsString,
        options: Option<TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        TaskManager::submit(
            self,
            &chat_id,
            &channel_type,
            &prompt,
            options.map(options_of).unwrap_or_default(),
        )
        .map_err(Error::into_app)
    }

    fn list_tasks(&self, chat_id: String) -> Result<Vec<Task>, AppError> {
        TaskManager::list_tasks(self, &chat_id, None).map_err(Error::into_app)
    }

    fn count_active_foreground_tasks(
        &self,
        excluded_chat_ids: &[String],
    ) -> Option<Result<f64, AppError>> {
        Some(
            TaskManager::count_active_foreground_tasks(self, excluded_chat_ids)
                .map(|n| n as f64)
                .map_err(Error::into_app),
        )
    }

    fn get_status(&self, task_id: String) -> Result<Option<Task>, AppError> {
        TaskManager::get_status(self, &task_id).map_err(Error::into_app)
    }

    fn list_active_tasks(&self, chat_id: String) -> Result<Vec<Task>, AppError> {
        TaskManager::list_active_tasks(self, &chat_id).map_err(Error::into_app)
    }

    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        TaskManager::list_all_active_tasks(self).map_err(Error::into_app)
    }

    fn fail(&self, task_id: String, error: String) -> Result<(), AppError> {
        TaskManager::fail(self, &task_id, &error.as_str().into()).map_err(Error::into_app)
    }

    fn has_active_foreground_tasks(&self) -> Result<bool, AppError> {
        TaskManager::has_active_foreground_tasks(self, &[]).map_err(Error::into_app)
    }

    fn cancel(&self, task_id: String) -> Result<(), AppError> {
        TaskManager::cancel(self, &task_id, None)
            .map(drop)
            .map_err(Error::into_app)
    }

    fn on(&self, event: &'static str, listener: TaskListener) {
        let key = Rc::as_ptr(&listener).cast::<u8>() as usize;
        let id = TaskManager::on(self, event, move |e| listener(e.task_id()));
        self.control_listeners.borrow_mut().push((event, key, id));
    }

    fn off(&self, event: &'static str, listener: &TaskListener) {
        let key = Rc::as_ptr(listener).cast::<u8>() as usize;
        let found = {
            let mut added = self.control_listeners.borrow_mut();
            // As `off` does, the one added last.
            added
                .iter()
                .rposition(|&(name, k, _)| name == event && k == key)
                .map(|at| added.remove(at))
        };
        if let Some((_, _, id)) = found {
            TaskManager::off(self, event, id);
        }
    }
}

impl ReplayTasks for TaskManager {
    fn replay_holds(&self) -> &ReplayHolds {
        &self.replay_holds
    }

    fn get_status(&self, task_id: &str) -> Option<Task> {
        read("get_status", TaskManager::get_status(self, task_id))
    }

    fn find_lineage_root_id(&self, task_id: &str) -> Option<String> {
        read(
            "find_lineage_root_id",
            TaskManager::find_lineage_root_id(self, task_id),
        )
    }

    fn find_latest_lineage_task(&self, root_id: &str) -> Option<Task> {
        read(
            "find_latest_lineage_task",
            TaskManager::find_latest_lineage_task(self, root_id),
        )
    }

    fn try_get_status(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        TaskManager::get_status(self, task_id).map_err(Error::into_app)
    }

    fn try_find_lineage_root_id(&self, task_id: &str) -> Result<Option<String>, AppError> {
        TaskManager::find_lineage_root_id(self, task_id).map_err(Error::into_app)
    }

    fn try_find_latest_lineage_task(&self, root_id: &str) -> Result<Option<Task>, AppError> {
        TaskManager::find_latest_lineage_task(self, root_id).map_err(Error::into_app)
    }

    fn set_aside_blocked(&self, task_id: &str) -> Result<(), AppError> {
        TaskManager::set_aside_blocked(self, task_id).map_err(Error::into_app)
    }
}

/// The reads of the trait cannot throw.
fn read<T>(name: &str, result: Result<Option<T>, Error>) -> Option<T> {
    result.unwrap_or_else(|error| {
        log(
            Level::Debug,
            "A task read failed",
            [("read", name.into()), ("error", error.message().into())],
        );
        None
    })
}

impl TaskEvents for TaskManager {
    fn on(&self, event: &'static str, listener: Box<dyn Fn(&str)>) {
        TaskManager::on(self, event, move |e| {
            listener(e.task_id());
            Ok(())
        });
    }

    fn try_on(&self, event: &'static str, listener: Box<TaskEventListener>) {
        TaskManager::on(self, event, move |e| listener(e.task_id()));
    }
}

impl RowReader for TaskManager {
    fn row(&self, task_id: &str) -> Result<Option<Row>, AppError> {
        Ok(TaskManager::get_status(self, task_id)
            .map_err(Error::into_app)?
            .as_ref()
            .map(Row::from))
    }
}

impl BenchTasks for TaskManager {
    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        TaskManager::list_all_active_tasks(self).map_err(Error::into_app)
    }

    fn add_progress(&self, task_id: &str, note: &JsString) -> Result<(), AppError> {
        let update = sb_contracts::tasks::types::TaskProgressUpdate::Text(note.clone());
        TaskManager::add_progress(self, task_id, &update).map_err(Error::into_app)
    }
}
