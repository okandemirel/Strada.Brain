//! `dashboard/learning-workspace-bridge.ts`: learning and daemon events as workspace events.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::{
    MonitorAgentActivity, MonitorTaskUpdate, WorkspaceBudgetExceeded, WorkspaceBudgetWarning,
    WorkspaceEvent, WorkspaceModeSuggest,
};
use sb_js::JsString;
use sb_rt::{Bus, BusListener, Handled};

type Off = Box<dyn FnOnce()>;

fn listen<E: sb_rt::Event + 'static>(
    bus: &Bus<E>,
    name: &'static str,
    listener: impl Fn(&E) + 'static,
) -> Off {
    let listener: BusListener<E> = Rc::new(move |event: &E| {
        listener(event);
        Handled::Done(Ok(()))
    });
    bus.on(name, &listener);
    let bus = bus.clone();
    Box::new(move || bus.off(name, &listener))
}

/// `createLearningWorkspaceBridge(learningBus, daemonBus, workspaceBus)`.
pub struct LearningWorkspaceBridge {
    learning: Bus<LearningEvent>,
    daemon: Bus<DaemonEvent>,
    workspace: WorkspaceBus,
    listeners: RefCell<Vec<Off>>,
}

impl LearningWorkspaceBridge {
    pub fn new(
        learning_bus: Bus<LearningEvent>,
        daemon_bus: Bus<DaemonEvent>,
        workspace_bus: WorkspaceBus,
    ) -> Self {
        Self {
            learning: learning_bus,
            daemon: daemon_bus,
            workspace: workspace_bus,
            listeners: RefCell::default(),
        }
    }

    pub fn start(&self) {
        let mut listeners = self.listeners.borrow_mut();

        let workspace = self.workspace.clone();
        listeners.push(listen(&self.learning, "tool:result", move |event| {
            let LearningEvent::ToolResult(event) = event else {
                return;
            };
            let outcome = if event.success { "success" } else { "failed" };
            workspace.emit(&WorkspaceEvent::MonitorAgentActivity(
                MonitorAgentActivity {
                    // No producer of `tool:result` puts a task id on it.
                    task_id: None,
                    action: "tool_execute".to_owned(),
                    tool: Some(event.tool_name.clone()),
                    detail: JsString::from(format!("{}: {outcome}", event.tool_name)),
                    timestamp: event.timestamp,
                    conversation_id: None,
                },
            ));
        }));

        let workspace = self.workspace.clone();
        listeners.push(listen(
            &self.learning,
            "goal:status-changed",
            move |event| {
                let LearningEvent::GoalStatusChanged(event) = event else {
                    return;
                };
                workspace.emit(&WorkspaceEvent::MonitorTaskUpdate(MonitorTaskUpdate {
                    root_id: event.root_id.clone(),
                    node_id: event.node_id.clone(),
                    status: event.status.as_str().to_owned(),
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
            },
        ));

        // The reason quotes the goal's request, so it keeps the goal's scope.
        let workspace = self.workspace.clone();
        listeners.push(listen(&self.daemon, "goal:started", move |event| {
            let DaemonEvent::GoalStarted(event) = event else {
                return;
            };
            let mut reason = JsString::from("Goal started: ");
            reason = sb_js::js_concat(&[&reason, &event.task_description]);
            workspace.emit(&WorkspaceEvent::WorkspaceModeSuggest(
                WorkspaceModeSuggest {
                    mode: "monitor".to_owned(),
                    reason,
                    conversation_id: event.conversation_id.clone().filter(|c| !c.is_empty()),
                },
            ));
        }));

        let workspace = self.workspace.clone();
        listeners.push(listen(&self.daemon, "budget:warning", move |event| {
            let DaemonEvent::BudgetWarning(event) = event else {
                return;
            };
            workspace.emit(&WorkspaceEvent::BudgetWarning(WorkspaceBudgetWarning {
                source: event.source.clone(),
                pct: event.pct,
                used_usd: event.used_usd,
                limit_usd: event.limit_usd,
            }));
        }));

        let workspace = self.workspace.clone();
        listeners.push(listen(&self.daemon, "budget:exceeded", move |event| {
            let DaemonEvent::BudgetExceeded(event) = event else {
                return;
            };
            workspace.emit(&WorkspaceEvent::BudgetExceeded(WorkspaceBudgetExceeded {
                source: event.source.clone(),
                pct: event.pct,
                used_usd: event.used_usd,
                limit_usd: event.limit_usd,
                is_global: event.is_global,
            }));
        }));
    }

    pub fn stop(&self) {
        for off in self.listeners.take() {
            off();
        }
    }
}
