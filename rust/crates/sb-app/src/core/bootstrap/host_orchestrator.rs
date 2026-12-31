//! The orchestrator as the background executor takes it (`IOrchestrator`): the port and the
//! clock the runner drives, the supervisor admission and the liveness callback.

use std::any::Any;
use std::rc::Rc;

use sb_agent::agents::orchestrator::{
    EngineShell, Orchestrator, SupervisorAdmissionDecision, SupervisorAdmissionRequest,
};
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::runner::runner_factory::AgentCoreHooks;
use sb_tasks::tasks::background_executor::{SupervisorAdmitter, admission_hook};

pub struct HostOrchestrator(pub Rc<Orchestrator>);

impl IOrchestrator for HostOrchestrator {
    fn create_agent_core_port(&self) -> Result<Rc<dyn Any>, AppError> {
        let port = EngineShell(self.0.clone()).create_agent_core_port()?;
        Ok(Rc::new(port))
    }

    fn get_agent_core_clock(&self) -> Result<Rc<dyn Any>, AppError> {
        Ok(Rc::new(self.0.get_agent_core_clock()))
    }

    fn supervisor_admission(&self) -> Option<Rc<dyn Any>> {
        Some(admission_hook(Rc::new(Admitter(self.0.clone()))))
    }

    fn set_liveness_callback(&self, callback: Rc<dyn Fn()>) {
        self.0.set_liveness_callback(callback);
    }
}

struct Admitter(Rc<Orchestrator>);

impl SupervisorAdmitter for Admitter {
    fn evaluate_supervisor_admission(
        &self,
        params: SupervisorAdmissionRequest,
    ) -> LocalFuture<'static, Result<SupervisorAdmissionDecision, AppError>> {
        let orchestrator = self.0.clone();
        Box::pin(async move {
            orchestrator
                .evaluate_supervisor_admission(params)
                .await
                .map_err(sb_agent::error::AgentError::into_app_error)
        })
    }
}
