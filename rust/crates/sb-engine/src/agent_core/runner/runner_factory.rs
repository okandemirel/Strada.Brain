//! `agent-core/runner/runner-factory.ts`: the runner over a host orchestrator's port and
//! gateway.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_kernel::agent_core::control::control_plane::{ControlPlaneDeps, create_control_plane};
use sb_kernel::agent_core::control::failure_ledger::HealthCore;
use sb_kernel::agent_core::control::policy::PolicySeed;
use sb_kernel::agent_core::model::model_gateway::ModelGateway;
use sb_rt::agent_core::control::clock::Clock;

use super::agent_runner::{AgentRunner, RunnerMode};
use super::orchestrator_port::OrchestratorPort;
use super::v2_agent_runner::{V2AgentRunner, V2RunnerDeps};
use crate::error::EngineError;

/// What a host's port factory hands out.
pub struct AgentCorePort {
    pub port: Rc<dyn OrchestratorPort>,
    pub gateway: Rc<ModelGateway>,
    pub seed: PolicySeed,
    pub create_health_core: Box<dyn Fn() -> Rc<dyn HealthCore>>,
}

/// The two wiring hooks a host has.
pub trait AgentCoreHooks {
    fn get_agent_core_clock(&self) -> Result<Rc<dyn Clock>, AppError>;
    fn create_agent_core_port(&self) -> Result<AgentCorePort, AppError>;
}

/// The part of the orchestrator the factory reads. A host without the wiring hooks answers
/// `None`, which is refused.
pub trait RunnerHostOrchestrator {
    fn agent_core_hooks(&self) -> Option<&dyn AgentCoreHooks>;
}

/// The runner for `mode`, built afresh on each call.
pub fn select_agent_runner(
    orchestrator: &dyn RunnerHostOrchestrator,
    mode: RunnerMode,
) -> Result<Rc<dyn AgentRunner>, AppError> {
    let Some(hooks) = orchestrator.agent_core_hooks() else {
        let error = EngineError::MissingWiringHooks { mode };
        return Err(AppError::new(error.to_string()));
    };
    let AgentCorePort {
        port,
        gateway,
        seed,
        create_health_core,
    } = hooks.create_agent_core_port()?;
    let clock = hooks.get_agent_core_clock()?;
    let control_plane = create_control_plane(ControlPlaneDeps {
        clock: clock.clone(),
        seed,
        create_health_core,
        learning: None,
        ring_capacity: None,
    });
    Ok(Rc::new(V2AgentRunner::new(V2RunnerDeps {
        control_plane,
        gateway,
        port,
        clock,
    })))
}
