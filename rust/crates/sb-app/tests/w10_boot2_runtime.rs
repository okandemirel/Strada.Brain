//! `initializeWorkspaceRuntime`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use sb_agent::agents::orchestrator::Offer;
use sb_app::core::bootstrap::node_bridge::{BridgeOrchestrator, ExecuteNode, WorkerRunner};
use sb_app::core::bootstrap::workspace_runtime::*;
use sb_contracts::AppError;
use sb_contracts::core::event_bus::typed_event_bus;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::traits::MonitorSink;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_rt::{Task, start};
use sb_tasks::tasks::background_executor::{WorkerRunOutput, WorkerRunParams};

#[derive(Clone, Default)]
struct Calls(Rc<RefCell<Vec<&'static str>>>);

impl Calls {
    fn add(&self, name: &'static str) {
        self.0.borrow_mut().push(name);
    }
    fn count(&self, name: &str) -> usize {
        self.0.borrow().iter().filter(|call| **call == name).count()
    }
}

struct Orchestrator(Calls);

impl RuntimeOrchestrator for Orchestrator {
    fn set_workspace_bus(&self, _: WorkspaceBus) {
        self.0.add("orchestrator bus");
    }
    fn set_monitor_lifecycle(&self, _: Rc<dyn MonitorSink>) {
        self.0.add("orchestrator lifecycle");
    }
    fn set_goal_storage(&self, _: Rc<GoalStorage>) {
        self.0.add("goal storage");
    }
}

struct Executor(Calls);

impl WorkerRunner for Executor {
    fn run_worker_envelope(
        &self,
        _: Rc<dyn IOrchestrator>,
        _: WorkerRunParams,
    ) -> Task<Result<WorkerRunOutput, AppError>> {
        start(async { Ok(WorkerRunOutput::default()) })
    }
}

impl RuntimeExecutor for Executor {
    fn set_workspace_bus(&self, _: WorkspaceBus) {
        self.0.add("executor bus");
    }
    fn set_monitor_lifecycle(&self, _: Rc<dyn MonitorSink>) {
        self.0.add("executor lifecycle");
    }
}

struct Supervisor(Calls);

impl RuntimeSupervisor for Supervisor {
    fn set_execute_node(&self, _: ExecuteNode) {
        self.0.add("execute node");
    }
    fn set_event_emitter(&self, _: WorkspaceBus) {
        self.0.add("event emitter");
    }
}

struct Dashboard(Calls);

impl RuntimeDashboard for Dashboard {
    fn set_workspace_bus(&self, _: WorkspaceBus) {
        self.0.add("dashboard");
    }
}

struct Agents(Calls);

impl RuntimeAgentManager for Agents {
    fn set_workspace_runtime(&self, _: WorkspaceBus, _: Rc<dyn MonitorSink>) {
        self.0.add("agents");
    }
}

struct Bridged;

impl BridgeOrchestrator for Bridged {
    fn handle(&self) -> Rc<dyn IOrchestrator> {
        struct Host;
        impl IOrchestrator for Host {
            fn create_agent_core_port(&self) -> Result<Rc<dyn Any>, AppError> {
                unreachable!()
            }
            fn get_agent_core_clock(&self) -> Result<Rc<dyn Any>, AppError> {
                unreachable!()
            }
        }
        Rc::new(Host)
    }
    fn tool_offered_now(&self, _: &str) -> Offer {
        Offer {
            offered: true,
            reason: None,
        }
    }
}

#[test]
fn wires_supervisor_execution_before_channel_startup_completes() {
    sb_rt::run(async {
        let calls = Calls::default();
        let mut servers = Vec::new();
        initialize_workspace_runtime(WorkspaceRuntimeParams {
            learning_event_bus: None,
            daemon_event_bus: None,
            broadcast: None,
            orchestrator: &Orchestrator(calls.clone()),
            background_executor: Rc::new(Executor(calls.clone())),
            supervisor_brain: Some(Rc::new(Supervisor(calls.clone()))),
            dashboard: Some(Rc::new(Dashboard(calls.clone()))),
            agent_manager: Some(Rc::new(Agents(calls.clone()))),
            stoppable_servers: Some(&mut servers),
            channel_type: Some("cli".into()),
            orchestrator_for_supervisor_bridge: Rc::new(Bridged),
            goal_storage: None,
        });
        assert_eq!(
            calls.count("orchestrator bus") + calls.count("executor bus"),
            2
        );
        assert_eq!(
            calls.count("orchestrator lifecycle") + calls.count("executor lifecycle"),
            2
        );
        for once in ["execute node", "event emitter", "dashboard", "agents"] {
            assert_eq!(calls.count(once), 1, "{once}");
        }
        assert_eq!(calls.count("goal storage"), 0);
        assert!(servers.is_empty());
    })
    .unwrap();
}

#[test]
fn the_bridges_that_were_started_are_the_ones_stopped() {
    sb_rt::run(async {
        let calls = Calls::default();
        let mut servers = Vec::new();
        initialize_workspace_runtime(WorkspaceRuntimeParams {
            learning_event_bus: Some(typed_event_bus()),
            daemon_event_bus: Some(typed_event_bus()),
            broadcast: Some(Rc::new(|_| Ok(()))),
            orchestrator: &Orchestrator(calls.clone()),
            background_executor: Rc::new(Executor(calls.clone())),
            supervisor_brain: None,
            dashboard: None,
            agent_manager: None,
            stoppable_servers: Some(&mut servers),
            channel_type: None,
            orchestrator_for_supervisor_bridge: Rc::new(Bridged),
            goal_storage: None,
        });
        assert_eq!(servers.len(), 2);
        for server in servers {
            server.stop().await.unwrap();
        }
    })
    .unwrap();
}
