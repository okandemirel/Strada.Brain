//! Submitting a task.

use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::UserContent;
use sb_contracts::channels::channel_messages_interface::Attachment;
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::goals::types::GoalTree;
use sb_contracts::tasks::orchestrator_contract::{IOrchestrator, ProgressSink};
use sb_contracts::tasks::types::{
    SupervisorMode, Task, TaskId, TaskStatus, TaskWorkspacePolicy, generate_task_id,
};
use sb_js::JsString;
use sb_rt::{AbortController, date_now};

use super::events::TaskEvent;
use super::lifecycle::TaskManager;
use crate::Error;
use crate::js::{Level, head, log};

const MAX_LIVE_ORCHESTRATORS: usize = 500;

/// The optional settings of `submit`.
#[derive(Clone, Default)]
pub struct SubmitOptions {
    /// Defaults to `user`; daemon-initiated tasks pass `daemon`.
    pub origin: Option<TaskOrigin>,
    pub trigger_name: Option<String>,
    pub workspace_policy: Option<TaskWorkspacePolicy>,
    /// "off": run as ONE agent.
    pub supervisor_mode: Option<SupervisorMode>,
    pub goal_tree: Option<GoalTree>,
    pub force_shared_planning: Option<bool>,
    pub user_content: Option<UserContent>,
    pub attachments: Option<Vec<Attachment>>,
    pub orchestrator: Option<Rc<dyn IOrchestrator>>,
    pub conversation_id: Option<String>,
    pub user_id: Option<String>,
    pub parent_id: Option<TaskId>,
    pub goal_root_id: Option<String>,
    pub agent_id: Option<String>,
    /// The campaign this task serves.
    pub campaign_id: Option<String>,
}

impl TaskManager {
    /// Submit a new task for background execution.
    ///
    /// # Errors
    ///
    /// What the storage or a `task:created` listener threw.
    pub fn submit(
        &self,
        chat_id: &str,
        channel_type: &str,
        prompt: &JsString,
        options: SubmitOptions,
    ) -> Result<Task, Error> {
        let now = date_now();

        let task = Task {
            estimated_cost_usd: None,
            id: generate_task_id().map_err(|e| Error::Id(e.to_string()))?,
            chat_id: chat_id.to_owned(),
            channel_type: channel_type.to_owned(),
            conversation_id: options.conversation_id,
            monitor_scope: None,
            user_id: options.user_id,
            goal_root_id: options.goal_root_id,
            agent_id: options.agent_id,
            campaign_id: options.campaign_id,
            title: head(prompt, 80),
            status: TaskStatus::Pending,
            prompt: prompt.clone(),
            result: None,
            verification: None,
            error: None,
            progress: Vec::new(),
            created_at: now,
            updated_at: now,
            cancel_reason: None,
            completed_at: None,
            parent_id: options.parent_id,
            origin: Some(options.origin.unwrap_or(TaskOrigin::User)),
            trigger_name: options.trigger_name,
            workspace_policy: options.workspace_policy,
            supervisor_mode: options.supervisor_mode,
            goal_tree: options.goal_tree,
            force_shared_planning: options.force_shared_planning,
            user_content: options.user_content,
            attachments: options.attachments,
            orchestrator: options.orchestrator.clone(),
        };

        self.storage.save(&task)?;
        if let Some(submitted) = self.submitted_here.borrow_mut().as_mut() {
            submitted.insert(task.id.clone());
        }
        if let Some(orchestrator) = options.orchestrator {
            self.remember_orchestrator(&task.id, orchestrator);
        }
        log(
            Level::Info,
            "Task submitted",
            [
                ("taskId", task.id.as_str().into()),
                ("chatId", chat_id.into()),
                ("promptLength", (prompt.len() as f64).into()),
            ],
        );
        self.emit(&TaskEvent::Created(Box::new(task.clone())))?;

        // Enqueue for execution
        let controller = AbortController::new();
        self.abort_controllers
            .borrow_mut()
            .insert(task.id.clone(), controller.clone());

        // Held by the run, as the source's closure holds it: a run that outlives the last handle
        // of the manager still records its progress.
        let manager = self.this.upgrade();
        let task_id = task.id.clone();
        let on_progress: ProgressSink = Rc::new(move |message| {
            if let Some(manager) = &manager {
                // The sink of the contract returns nothing, so a throw ends here.
                let _ = manager.add_progress(&task_id, &message);
            }
        });
        if let Err(error) =
            self.executor
                .enqueue(task.clone(), controller.signal().clone(), on_progress)
        {
            // A full queue throws after marking the task failed. The throw must not escape
            // `submit`: callers run it fire-and-forget.
            let dropped = self.abort_controllers.borrow_mut().remove(&task.id);
            drop(dropped);
            log(
                Level::Warn,
                "Task enqueue rejected; returning task without execution",
                [
                    ("taskId", task.id.as_str().into()),
                    ("error", error.message.into()),
                ],
            );
        }

        Ok(task)
    }

    pub fn attach_goal_root(&self, task_id: &str, goal_root_id: &str) -> Result<(), Error> {
        Ok(self.storage.update_goal_root(task_id, goal_root_id)?)
    }

    /// The orchestrator a replay must run under: the row's (never set in SQLite) or the
    /// remembered live one.
    pub(super) fn replay_orchestrator(&self, task: &Task) -> Option<Rc<dyn IOrchestrator>> {
        task.orchestrator
            .clone()
            .or_else(|| self.live_orchestrators.borrow().get(&task.id).cloned())
    }

    /// Whether the replay must re-enter shared planning, as the original submit decided.
    pub(super) fn replay_forces_shared_planning(task: &Task) -> Option<bool> {
        task.force_shared_planning.filter(|force| *force)
    }

    fn remember_orchestrator(&self, task_id: &str, orchestrator: Rc<dyn IOrchestrator>) {
        let mut live = self.live_orchestrators.borrow_mut();
        let replaced = live.replace(task_id.to_owned(), orchestrator);
        // Bounded: the oldest entries belong to long-terminal ancestors nobody replays.
        let evicted = if live.len() > MAX_LIVE_ORCHESTRATORS {
            live.pop_front()
        } else {
            None
        };
        drop(live);
        drop((replaced, evicted));
    }
}
