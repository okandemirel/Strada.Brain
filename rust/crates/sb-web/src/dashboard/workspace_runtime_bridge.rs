//! `dashboard/workspace-runtime-bridge.ts`: the monitor's buttons applied to the task manager
//! and to goal storage.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::dashboard::task_feed::TaskRecovery;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::{
    MonitorMoveTask, MonitorTaskRef, MonitorTaskUpdate, Severity, WorkspaceEvent,
    WorkspaceNotification,
};
use sb_contracts::goals::types::{GoalNode, ReviewStatus};
use sb_contracts::tasks::types::TaskCancelReason;
use sb_goals::goals::goal_storage::{GoalStorage, NodeUpdate};
use sb_js::json::Value;
use sb_log::{Meta, get_logger};
use sb_rt::{BusListener, Handled, Thrown};

use super::episode_goal_roots::{EpisodeGoalRoots, episode_goal_roots_for};

const GOAL_NODE_STATUSES: [&str; 5] = ["pending", "executing", "completed", "failed", "skipped"];

/// `getLogger().debug(…)`: it throws before the logger is made.
fn debug(message: &str, entries: &[(&str, Option<Value>)]) -> Result<(), Thrown> {
    let logger = get_logger().map_err(|e| Thrown(e.to_string()))?;
    let meta: Meta = entries
        .iter()
        .filter_map(|(key, value)| Some((*key, value.clone()?)))
        .collect();
    let _ = logger.debug(message, Some(meta));
    Ok(())
}

fn thrown(error: impl std::fmt::Display) -> Thrown {
    Thrown(error.to_string())
}

fn app_thrown(error: AppError) -> Thrown {
    Thrown(error.message)
}

fn review_status(node: &GoalNode) -> &str {
    node.review_status
        .as_ref()
        .map_or("none", ReviewStatus::as_str)
}

struct Bridge {
    bus: WorkspaceBus,
    goals: Option<Rc<GoalStorage>>,
    tasks: Rc<dyn TaskRecovery>,
    episode_goal_roots: Rc<EpisodeGoalRoots>,
}

impl Bridge {
    fn notify(&self, severity: Severity, title: &str, message: &str) {
        self.bus.emit(&WorkspaceEvent::WorkspaceNotification(
            WorkspaceNotification {
                title: title.into(),
                message: message.into(),
                severity,
            },
        ));
    }

    /// The goal node a card stands for. A card's root is its board, which for a decomposed
    /// goal is the monitor episode: the board id is tried as a goal root first, then the goal
    /// trees that board shows.
    fn find_board_goal_node(
        &self,
        store: &GoalStorage,
        root_id: &str,
        node_id: &str,
    ) -> Result<Option<GoalNode>, Thrown> {
        let roots = std::iter::once(root_id.to_owned())
            .chain(self.episode_goal_roots.goal_roots_of(root_id));
        for goal_root_id in roots {
            let tree = store.get_tree(&goal_root_id).map_err(thrown)?;
            if let Some(node) = tree.as_ref().and_then(|tree| tree.nodes.get(node_id)) {
                return Ok(Some(node.clone()));
            }
        }
        Ok(None)
    }

    fn handle_task_update(&self, update: &MonitorTaskUpdate) -> Result<(), Thrown> {
        let Some(goals) = &self.goals else {
            return Ok(());
        };
        if !GOAL_NODE_STATUSES.contains(&update.status.as_str()) {
            return Ok(());
        }
        let tree = goals.get_tree(&update.root_id).map_err(thrown)?;
        let node = tree.as_ref().and_then(|t| t.nodes.get(&update.node_id));
        let Some(node) = node else {
            return debug(
                "monitor:task_update dropped — goal tree or node not found in storage",
                &[
                    ("rootId", Some(update.root_id.clone().into())),
                    ("nodeId", Some(update.node_id.clone().into())),
                    ("treeFound", Some(tree.is_some().into())),
                ],
            );
        };
        let output = update
            .output
            .clone()
            .filter(|o| !sb_js::trim_units(o.units()).is_empty());
        goals
            .update_node_status(
                &node.id,
                &update.status,
                NodeUpdate {
                    result: output.or_else(|| node.result.clone()),
                    error: update.error.clone().or_else(|| node.error.clone()),
                    retry_count: node.retry_count,
                    redecomposition_count: node.redecomposition_count,
                    review_status: Some(
                        update
                            .review_status
                            .as_deref()
                            .unwrap_or_else(|| review_status(node))
                            .into(),
                    ),
                    review_iterations: Some(node.review_iterations.unwrap_or(0.0)),
                },
            )
            .map_err(thrown)
    }

    fn handle_retry(&self, action: &MonitorTaskRef) -> Result<(), Thrown> {
        let next = match (present(&action.task_id), present(&action.root_id)) {
            (Some(task_id), _) => self.tasks.retry_task(task_id),
            (None, Some(root_id)) => self
                .tasks
                .retry_goal_root(root_id, action.node_id.as_deref()),
            (None, None) => Ok(false),
        };
        if next.map_err(app_thrown)? {
            self.notify(
                Severity::Info,
                "Retry queued",
                "I queued a new recovery attempt for the selected task.",
            );
        } else {
            self.notify(
                Severity::Warning,
                "Retry unavailable",
                "The selected task could not be retried. It may already be running or no saved checkpoint was found.",
            );
        }
        Ok(())
    }

    fn handle_resume(&self, action: &MonitorTaskRef) -> Result<(), Thrown> {
        let next = match (present(&action.task_id), present(&action.root_id)) {
            (Some(task_id), _) => self.tasks.resume_task(task_id),
            (None, Some(root_id)) => self.tasks.resume_goal_root(root_id),
            (None, None) => Ok(false),
        };
        if next.map_err(app_thrown)? {
            self.notify(
                Severity::Info,
                "Resume queued",
                "I queued a resume run from the strongest saved checkpoint.",
            );
        } else {
            self.notify(
                Severity::Warning,
                "Resume unavailable",
                "The selected task could not be resumed. It may already be active or the checkpoint is no longer available.",
            );
        }
        Ok(())
    }

    /// A person clicked cancel in the monitor.
    fn handle_cancel(&self, action: &MonitorTaskRef) -> Result<(), Thrown> {
        let cancelled = match (present(&action.task_id), present(&action.root_id)) {
            (Some(task_id), _) => self.tasks.cancel(task_id, TaskCancelReason::User),
            (None, Some(root_id)) => self.tasks.cancel_goal_root(root_id, TaskCancelReason::User),
            (None, None) => Ok(false),
        };
        if cancelled.map_err(app_thrown)? {
            self.notify(
                Severity::Info,
                "Task cancelled",
                "The selected task was cancelled.",
            );
        } else {
            self.notify(
                Severity::Warning,
                "Cancel unavailable",
                "The selected task could not be cancelled. It may already be finished.",
            );
        }
        Ok(())
    }

    fn handle_move_task(&self, move_task: &MonitorMoveTask) -> Result<(), Thrown> {
        let Some(goals) = &self.goals else {
            return Ok(());
        };
        let (Some(root_id), Some(node_id)) =
            (present(&move_task.root_id), present(&move_task.node_id))
        else {
            let string = |v: &Option<String>| v.clone().map(Value::from);
            return debug(
                "monitor:move_task dropped — missing rootId or nodeId",
                &[
                    ("rootId", string(&move_task.root_id)),
                    ("nodeId", string(&move_task.node_id)),
                    ("taskId", string(&move_task.task_id)),
                ],
            );
        };
        let new_status = move_task.new_status.as_deref();
        let Some(new_status) = new_status.filter(|s| GOAL_NODE_STATUSES.contains(s)) else {
            return debug(
                "monitor:move_task dropped — missing or invalid newStatus",
                &[("newStatus", new_status.map(Value::from))],
            );
        };

        let Some(node) = self.find_board_goal_node(goals, root_id, node_id)? else {
            debug(
                "monitor:move_task dropped — goal tree or node not found",
                &[
                    ("rootId", Some(root_id.into())),
                    ("nodeId", Some(node_id.into())),
                ],
            )?;
            // Say why the card snaps back.
            self.notify(
                Severity::Warning,
                "Move not applied",
                "This card is not a stored goal step, so its status cannot be changed from the board.",
            );
            return Ok(());
        };

        let new_review_status = move_task
            .new_review_status
            .as_deref()
            .or(move_task.review_status.as_deref())
            .or((new_status == "pending").then_some("none"));
        goals
            .update_node_status(
                &node.id,
                new_status,
                NodeUpdate {
                    result: node.result.clone(),
                    error: node.error.clone(),
                    retry_count: node.retry_count,
                    redecomposition_count: node.redecomposition_count,
                    review_status: Some(
                        new_review_status
                            .unwrap_or_else(|| review_status(&node))
                            .into(),
                    ),
                    review_iterations: Some(node.review_iterations.unwrap_or(0.0)),
                },
            )
            .map_err(thrown)?;

        // Confirmed under the board id the portal sent, where the card lives.
        self.bus
            .emit(&WorkspaceEvent::MonitorTaskUpdate(MonitorTaskUpdate {
                root_id: root_id.to_owned(),
                node_id: node_id.to_owned(),
                status: new_status.to_owned(),
                output: None,
                error: None,
                review_status: new_review_status
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                agent_id: None,
                phase: None,
                progress: None,
                elapsed: None,
                started_at: None,
                completed_at: None,
                conversation_id: None,
            }));

        let to = move_task.to_column.as_deref().unwrap_or(new_status);
        self.notify(
            Severity::Info,
            "Task moved",
            &format!("Task moved to {to} by user."),
        );
        Ok(())
    }

    fn handle(&self, event: &WorkspaceEvent) -> Result<(), Thrown> {
        match event {
            WorkspaceEvent::MonitorTaskUpdate(update) => self.handle_task_update(update),
            WorkspaceEvent::MonitorRetryTask(action) => self.handle_retry(action),
            WorkspaceEvent::MonitorResumeTask(action) => self.handle_resume(action),
            WorkspaceEvent::MonitorCancelTask(action) => self.handle_cancel(action),
            WorkspaceEvent::MonitorMoveTask(move_task) => self.handle_move_task(move_task),
            _ => Ok(()),
        }
    }
}

fn present(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

const EVENTS: [&str; 5] = [
    "monitor:task_update",
    "monitor:retry_task",
    "monitor:resume_task",
    "monitor:cancel_task",
    "monitor:move_task",
];

/// `createWorkspaceRuntimeBridge({ workspaceBus, goalStorage, taskManager })`.
pub struct WorkspaceRuntimeBridge {
    bridge: Rc<Bridge>,
    listeners: RefCell<Vec<(&'static str, BusListener<WorkspaceEvent>)>>,
}

impl WorkspaceRuntimeBridge {
    pub fn new(
        workspace_bus: WorkspaceBus,
        goal_storage: Option<Rc<GoalStorage>>,
        task_manager: Rc<dyn TaskRecovery>,
    ) -> Self {
        let episode_goal_roots = episode_goal_roots_for(&workspace_bus);
        Self {
            bridge: Rc::new(Bridge {
                bus: workspace_bus,
                goals: goal_storage,
                tasks: task_manager,
                episode_goal_roots,
            }),
            listeners: RefCell::default(),
        }
    }

    pub fn start(&self) {
        for name in EVENTS {
            let bridge = self.bridge.clone();
            let listener: BusListener<WorkspaceEvent> =
                Rc::new(move |event: &WorkspaceEvent| Handled::Done(bridge.handle(event)));
            self.bridge.bus.on(name, &listener);
            self.listeners.borrow_mut().push((name, listener));
        }
    }

    pub fn stop(&self) {
        for (name, listener) in self.listeners.take() {
            self.bridge.bus.off(name, &listener);
        }
    }
}
