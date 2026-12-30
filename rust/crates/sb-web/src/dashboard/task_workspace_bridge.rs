//! `dashboard/task-workspace-bridge.ts`: `TaskManager`'s events as workspace events, each frame
//! naming the scope of the task's owner.

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::dashboard::task_feed::{TaskFeed, TaskManagerEvent};
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::{
    MonitorAgentActivity, MonitorTaskUpdate, WorkspaceEvent,
};
use sb_goals::tasks::progress_signals::get_task_progress_message;
use sb_js::{JsString, js_concat};

use super::monitor_read_scope::task_origin;

/// Bound on remembered task and scope pairs; a miss falls back to the lookup.
const MAX_REMEMBERED_TASKS: usize = 1_000;

const EVENTS: [&str; 6] = [
    "task:created",
    "task:progress",
    "task:completed",
    "task:failed",
    "task:blocked",
    "task:cancelled",
];

struct Bridge {
    tasks: Rc<dyn TaskFeed>,
    bus: WorkspaceBus,
    scopes: RefCell<LinkedHashMap<String, String>>,
}

impl Bridge {
    fn remember(&self, task_id: &str, scope: String) {
        let mut scopes = self.scopes.borrow_mut();
        scopes.remove(task_id);
        scopes.insert(task_id.to_owned(), scope);
        if scopes.len() > MAX_REMEMBERED_TASKS {
            scopes.pop_front();
        }
    }

    /// The `conversationId` of a task's frames.
    fn scope_of(&self, task_id: &str) -> Option<String> {
        let known = self.scopes.borrow().get(task_id).cloned();
        let scope = known.or_else(|| {
            // A lookup that fails leaves the scope unknown.
            let task = self.tasks.get_status(task_id).ok().flatten()?;
            if task.chat_id.is_empty() {
                return None;
            }
            let scope = task_origin(task.user_id.as_deref(), &task.chat_id);
            self.remember(task_id, scope.clone());
            Some(scope)
        });
        scope.filter(|scope| !scope.is_empty())
    }

    fn activity(&self, task_id: &str, action: &str, detail: JsString) {
        let timestamp = sb_rt::date_now();
        let conversation_id = self.scope_of(task_id);
        self.bus.emit(&WorkspaceEvent::MonitorAgentActivity(
            MonitorAgentActivity {
                task_id: Some(task_id.to_owned()),
                action: action.to_owned(),
                tool: None,
                detail,
                timestamp,
                conversation_id,
            },
        ));
    }

    fn settle(&self, task_id: &str, status: &str) {
        self.bus
            .emit(&WorkspaceEvent::MonitorTaskUpdate(MonitorTaskUpdate {
                root_id: task_id.to_owned(),
                node_id: task_id.to_owned(),
                status: status.to_owned(),
                output: None,
                error: None,
                review_status: None,
                agent_id: None,
                phase: None,
                progress: None,
                elapsed: None,
                started_at: None,
                completed_at: None,
                conversation_id: None,
            }));
    }

    fn forget(&self, task_id: &str) {
        self.scopes.borrow_mut().remove(task_id);
    }

    fn on_event(&self, event: &TaskManagerEvent) {
        let text = |prefix: &str, rest: &JsString| js_concat(&[&JsString::from(prefix), rest]);
        match event {
            TaskManagerEvent::Created {
                id,
                chat_id,
                user_id,
                title,
                prompt,
            } => {
                if let Some(chat_id) = chat_id.as_deref().filter(|c| !c.is_empty()) {
                    self.remember(id, task_origin(user_id.as_deref(), chat_id));
                }
                let label = title
                    .clone()
                    .or_else(|| prompt.as_ref().map(|p| p.slice(0, Some(80))))
                    .unwrap_or_else(|| JsString::from(id.as_str()));
                self.activity(id, "task_created", text("Task started: ", &label));
            }
            TaskManagerEvent::Progress { task_id, message } => {
                self.activity(task_id, "task_progress", get_task_progress_message(message));
            }
            TaskManagerEvent::Completed { task_id } => {
                self.activity(task_id, "task_completed", "Task completed".into());
                self.forget(task_id);
                // In case the monitor lifecycle's end was not called.
                self.settle(task_id, "completed");
            }
            TaskManagerEvent::Failed { task_id, error } => {
                let detail = text("Task failed: ", &error.slice(0, Some(120)));
                self.activity(task_id, "task_failed", detail);
                self.forget(task_id);
                self.settle(task_id, "failed");
            }
            TaskManagerEvent::Blocked {
                task_id,
                checkpoint,
            } => {
                let detail = text("Task blocked: ", &checkpoint.slice(0, Some(120)));
                self.activity(task_id, "task_blocked", detail);
                self.settle(task_id, "blocked");
            }
            TaskManagerEvent::Cancelled { task_id } => {
                self.activity(task_id, "task_cancelled", "Task cancelled".into());
                self.forget(task_id);
            }
        }
    }
}

/// `createTaskWorkspaceBridge(taskManager, workspaceBus)`.
pub struct TaskWorkspaceBridge {
    bridge: Rc<Bridge>,
    listeners: RefCell<Vec<(&'static str, u64)>>,
}

impl TaskWorkspaceBridge {
    pub fn new(task_manager: Rc<dyn TaskFeed>, workspace_bus: WorkspaceBus) -> Self {
        Self {
            bridge: Rc::new(Bridge {
                tasks: task_manager,
                bus: workspace_bus,
                scopes: RefCell::default(),
            }),
            listeners: RefCell::default(),
        }
    }

    pub fn start(&self) {
        for name in EVENTS {
            let bridge = self.bridge.clone();
            let id = self.bridge.tasks.events().on(name, move |event| {
                bridge.on_event(event);
                Ok(())
            });
            self.listeners.borrow_mut().push((name, id));
        }
    }

    pub fn stop(&self) {
        for (name, id) in self.listeners.take() {
            self.bridge.tasks.events().off(name, id);
        }
        self.bridge.scopes.borrow_mut().clear();
    }
}
