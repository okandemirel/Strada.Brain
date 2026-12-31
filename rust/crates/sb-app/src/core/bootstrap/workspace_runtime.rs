//! `initializeWorkspaceRuntime` (`core/bootstrap.ts`): the workspace bus and everything that
//! reports on it or is handed it.

use std::rc::Rc;

use sb_contracts::core::event_bus::{LearningEvent, typed_event_bus};
use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_contracts::traits::MonitorSink;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_orchestrate::agents::multi::agent_manager::AgentManager;
use sb_orchestrate::supervisor::supervisor_brain::SupervisorBrain;
use sb_rt::{Bus, Task, start};
use sb_web::dashboard::learning_workspace_bridge::LearningWorkspaceBridge;
use sb_web::dashboard::monitor_bridge::{Broadcast, MonitorBridge};
use sb_web::dashboard::monitor_lifecycle::MonitorLifecycle;
use sb_web::dashboard::server::DashboardServer;

use super::node_bridge::{
    BridgeOrchestrator, ExecuteNode, NodeBridgeParams, WorkerRunner,
    create_supervisor_execute_node_bridge,
};
use crate::core::bootstrap_stages::bootstrap_stages_types::StoppableServer;

/// What is handed the workspace bus and the monitor lifecycle.
pub trait RuntimeOrchestrator {
    fn set_workspace_bus(&self, bus: WorkspaceBus);
    fn set_monitor_lifecycle(&self, lifecycle: Rc<dyn MonitorSink>);
    fn set_goal_storage(&self, storage: Rc<GoalStorage>);
}

impl RuntimeOrchestrator for Rc<sb_agent::agents::orchestrator::Orchestrator> {
    fn set_workspace_bus(&self, bus: WorkspaceBus) {
        sb_agent::agents::orchestrator::Orchestrator::set_workspace_bus(self, bus);
    }
    fn set_monitor_lifecycle(&self, lifecycle: Rc<dyn MonitorSink>) {
        sb_agent::agents::orchestrator::Orchestrator::set_monitor_lifecycle(self, lifecycle);
    }
    fn set_goal_storage(&self, storage: Rc<GoalStorage>) {
        sb_agent::agents::orchestrator::Orchestrator::set_goal_storage(self, storage);
    }
}

pub trait RuntimeExecutor: WorkerRunner {
    fn set_workspace_bus(&self, bus: WorkspaceBus);
    fn set_monitor_lifecycle(&self, lifecycle: Rc<dyn MonitorSink>);
}

impl RuntimeExecutor for Rc<sb_tasks::tasks::background_executor::BackgroundExecutor> {
    fn set_workspace_bus(&self, bus: WorkspaceBus) {
        (**self).set_workspace_bus(bus);
    }
    fn set_monitor_lifecycle(&self, lifecycle: Rc<dyn MonitorSink>) {
        (**self).set_monitor_lifecycle(lifecycle);
    }
}

pub trait RuntimeSupervisor {
    fn set_execute_node(&self, execute_node: ExecuteNode);
    fn set_event_emitter(&self, emitter: WorkspaceBus);
}

impl RuntimeSupervisor for Rc<SupervisorBrain> {
    fn set_execute_node(&self, execute_node: ExecuteNode) {
        (**self).set_execute_node(execute_node);
    }
    fn set_event_emitter(&self, emitter: WorkspaceBus) {
        (**self).set_event_emitter(Rc::new(emitter));
    }
}

pub trait RuntimeDashboard {
    fn set_workspace_bus(&self, bus: WorkspaceBus);
}

impl RuntimeDashboard for Rc<DashboardServer> {
    fn set_workspace_bus(&self, bus: WorkspaceBus) {
        (**self).set_workspace_bus(bus);
    }
}

pub trait RuntimeAgentManager {
    fn set_workspace_runtime(&self, bus: WorkspaceBus, lifecycle: Rc<dyn MonitorSink>);
}

impl RuntimeAgentManager for Rc<AgentManager> {
    fn set_workspace_runtime(&self, bus: WorkspaceBus, lifecycle: Rc<dyn MonitorSink>) {
        (**self).set_workspace_runtime(bus, lifecycle);
    }
}

struct LearningBridgeStop(LearningWorkspaceBridge);

impl StoppableServer for LearningBridgeStop {
    fn stop(self: Rc<Self>) -> Task<Result<(), String>> {
        self.0.stop();
        start(async { Ok(()) })
    }
}

struct MonitorBridgeStop(MonitorBridge);

impl StoppableServer for MonitorBridgeStop {
    fn stop(self: Rc<Self>) -> Task<Result<(), String>> {
        self.0.stop();
        start(async { Ok(()) })
    }
}

pub struct WorkspaceRuntimeParams<'a> {
    pub learning_event_bus: Option<Bus<LearningEvent>>,
    pub daemon_event_bus: Option<Bus<DaemonEvent>>,
    /// `channel.broadcastRaw`, for a channel that has one.
    pub broadcast: Option<Broadcast>,
    pub orchestrator: &'a dyn RuntimeOrchestrator,
    pub background_executor: Rc<dyn RuntimeExecutor>,
    pub supervisor_brain: Option<Rc<dyn RuntimeSupervisor>>,
    pub dashboard: Option<Rc<dyn RuntimeDashboard>>,
    pub agent_manager: Option<Rc<dyn RuntimeAgentManager>>,
    pub stoppable_servers: Option<&'a mut Vec<Rc<dyn StoppableServer>>>,
    pub channel_type: Option<String>,
    pub orchestrator_for_supervisor_bridge: Rc<dyn BridgeOrchestrator>,
    pub goal_storage: Option<Rc<GoalStorage>>,
}

struct Executor(Rc<dyn RuntimeExecutor>);

impl WorkerRunner for Executor {
    fn run_worker_envelope(
        &self,
        orchestrator: Rc<dyn sb_contracts::tasks::orchestrator_contract::IOrchestrator>,
        params: sb_tasks::tasks::background_executor::WorkerRunParams,
    ) -> Task<Result<sb_tasks::tasks::background_executor::WorkerRunOutput, sb_contracts::AppError>>
    {
        self.0.run_worker_envelope(orchestrator, params)
    }
}

pub fn initialize_workspace_runtime(mut params: WorkspaceRuntimeParams<'_>) -> WorkspaceBus {
    let workspace_bus: WorkspaceBus = typed_event_bus::<WorkspaceEvent>();

    if let (Some(learning), Some(daemon)) = (&params.learning_event_bus, &params.daemon_event_bus) {
        let bridge =
            LearningWorkspaceBridge::new(learning.clone(), daemon.clone(), workspace_bus.clone());
        bridge.start();
        if let Some(servers) = params.stoppable_servers.as_mut() {
            servers.push(Rc::new(LearningBridgeStop(bridge)));
        }
    }

    if let Some(broadcast) = params.broadcast.take() {
        let bridge = MonitorBridge::new(workspace_bus.clone(), broadcast);
        bridge.start();
        if let Some(servers) = params.stoppable_servers.as_mut() {
            servers.push(Rc::new(MonitorBridgeStop(bridge)));
        }
    }

    params.orchestrator.set_workspace_bus(workspace_bus.clone());
    let lifecycle: Rc<MonitorLifecycle> = Rc::new(MonitorLifecycle::new(workspace_bus.clone()));
    params
        .orchestrator
        .set_monitor_lifecycle(lifecycle.clone() as Rc<dyn MonitorSink>);
    if let Some(storage) = params.goal_storage.clone() {
        params.orchestrator.set_goal_storage(storage);
    }
    params
        .background_executor
        .set_workspace_bus(workspace_bus.clone());
    params
        .background_executor
        .set_monitor_lifecycle(lifecycle.clone() as Rc<dyn MonitorSink>);
    if let Some(manager) = &params.agent_manager {
        manager.set_workspace_runtime(workspace_bus.clone(), lifecycle as Rc<dyn MonitorSink>);
    }
    if let Some(brain) = &params.supervisor_brain {
        brain.set_execute_node(create_supervisor_execute_node_bridge(NodeBridgeParams {
            background_executor: Rc::new(Executor(params.background_executor.clone())),
            orchestrator: params.orchestrator_for_supervisor_bridge.clone(),
            workspace_bus: Some(workspace_bus.clone()),
            default_channel_type: params.channel_type.clone(),
        }));
        brain.set_event_emitter(workspace_bus.clone());
    }

    if let Some(dashboard) = &params.dashboard {
        dashboard.set_workspace_bus(workspace_bus.clone());
    }

    workspace_bus
}
