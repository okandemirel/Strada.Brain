//! What the executor calls on others, as traits, and the ported types behind each.

use std::any::Any;
use std::rc::Rc;

use sb_agent::agents::orchestrator::{SupervisorAdmissionDecision, SupervisorAdmissionRequest};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_budget::budget::policy::BudgetGateOptions;
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::runner::agent_runner::{AgentRunner, RunnerMode};
use sb_engine::agent_core::runner::runner_factory::{
    AgentCoreHooks, AgentCorePort, RunnerHostOrchestrator, select_agent_runner,
};
use sb_js::JsString;
use sb_rt::agent_core::control::clock::Clock;
use sb_workspace::agents::multi::workspace_lease_manager::{
    WorkspaceLeaseManager, WorkspaceLeaseRequest,
};

use crate::Error;
use crate::tasks::task_manager::TaskManager;

/// What the executor asks of the task manager. A method the original calls with `?.` has a
/// default that stands for its absence.
pub trait ExecutorTasks {
    fn update_status(&self, id: &str, status: TaskStatus) -> Result<(), AppError>;
    fn complete(&self, id: &str, result: &JsString) -> Result<(), AppError>;
    fn fail(&self, id: &str, error: &JsString) -> Result<(), AppError>;
    fn block(&self, id: &str, reason: &JsString) -> Result<(), AppError>;
    fn append_task_notice(&self, id: &str, notice: &JsString) -> Result<(), AppError>;
    fn announce_blocked_once(
        &self,
        id: &str,
        f: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        let _ = id;
        f()
    }
    fn attach_goal_root(&self, task_id: &str, goal_root_id: &str) -> Result<(), AppError> {
        let _ = (task_id, goal_root_id);
        Ok(())
    }
    fn retry_goal_root(&self, goal_root_id: &str) -> Result<Option<Task>, AppError>;
    fn replan_goal_root(
        &self,
        goal_root_id: &str,
        failure_reasons: &[JsString],
    ) -> Result<Option<Task>, AppError>;
    fn retry_task(&self, task_id: &str) -> Result<Option<Task>, AppError>;
    fn resume_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        let _ = task_id;
        Ok(None)
    }
    fn list_stuck_executing(&self, older_than_ms: f64) -> Result<Vec<Task>, AppError> {
        let _ = older_than_ms;
        Ok(Vec::new())
    }
    fn list_recoverable_tasks(&self, limit: f64) -> Result<Vec<Task>, AppError> {
        let _ = limit;
        Ok(Vec::new())
    }
    fn list_paused_by_restart(&self, limit: f64) -> Result<Vec<Task>, AppError> {
        let _ = limit;
        Ok(Vec::new())
    }
    fn list_tasks(&self, chat_id: &str, limit: f64) -> Result<Vec<Task>, AppError>;
    fn get_status(&self, id: &str) -> Result<Option<Task>, AppError>;
    fn has_active_foreground_tasks(&self) -> Result<bool, AppError> {
        Ok(false)
    }
    fn touch(&self, id: &str) -> Result<(), AppError> {
        let _ = id;
        Ok(())
    }
    /// The soft field `estimatedCostUsd` of a task; a stored task has none.
    fn estimated_cost_usd(&self, task_id: &str) -> Option<f64> {
        let _ = task_id;
        None
    }
    fn set_verification(&self, id: &str, verdict: &TaskTestVerdict) {
        let _ = (id, verdict);
    }
    /// `findLineageRootId?.()`: the outer `None` is a manager without it.
    fn find_lineage_root_id(&self, task_id: &str) -> Option<Result<Option<String>, AppError>> {
        let _ = task_id;
        None
    }
    /// `findLatestLineageTask?.()`.
    fn find_latest_lineage_task(&self, root_id: &str) -> Result<Option<Task>, AppError> {
        let _ = root_id;
        Ok(None)
    }
    /// `replayInFlight(manager, id)`.
    fn replay_in_flight(&self, task_id: &str) -> bool {
        let _ = task_id;
        false
    }
}

impl ExecutorTasks for TaskManager {
    fn update_status(&self, id: &str, status: TaskStatus) -> Result<(), AppError> {
        TaskManager::update_status(self, id, status).map_err(Error::into_app)
    }
    fn complete(&self, id: &str, result: &JsString) -> Result<(), AppError> {
        TaskManager::complete(self, id, result).map_err(Error::into_app)
    }
    fn fail(&self, id: &str, error: &JsString) -> Result<(), AppError> {
        TaskManager::fail(self, id, error).map_err(Error::into_app)
    }
    fn block(&self, id: &str, reason: &JsString) -> Result<(), AppError> {
        TaskManager::block(self, id, reason).map_err(Error::into_app)
    }
    fn append_task_notice(&self, id: &str, notice: &JsString) -> Result<(), AppError> {
        TaskManager::append_task_notice(self, id, notice).map_err(Error::into_app)
    }
    fn announce_blocked_once(
        &self,
        id: &str,
        f: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        TaskManager::announce_blocked_once(self, id, || f().map_err(Error::Thrown))
            .map_err(Error::into_app)
    }
    fn attach_goal_root(&self, task_id: &str, goal_root_id: &str) -> Result<(), AppError> {
        TaskManager::attach_goal_root(self, task_id, goal_root_id).map_err(Error::into_app)
    }
    fn retry_goal_root(&self, goal_root_id: &str) -> Result<Option<Task>, AppError> {
        TaskManager::retry_goal_root(self, goal_root_id, None).map_err(Error::into_app)
    }
    fn replan_goal_root(
        &self,
        goal_root_id: &str,
        failure_reasons: &[JsString],
    ) -> Result<Option<Task>, AppError> {
        TaskManager::replan_goal_root(self, goal_root_id, failure_reasons).map_err(Error::into_app)
    }
    fn retry_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        TaskManager::retry_task(self, task_id).map_err(Error::into_app)
    }
    fn resume_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        TaskManager::resume_task(self, task_id).map_err(Error::into_app)
    }
    fn list_stuck_executing(&self, older_than_ms: f64) -> Result<Vec<Task>, AppError> {
        TaskManager::list_stuck_executing(self, older_than_ms).map_err(Error::into_app)
    }
    fn list_recoverable_tasks(&self, limit: f64) -> Result<Vec<Task>, AppError> {
        TaskManager::list_recoverable_tasks(self, Some(limit)).map_err(Error::into_app)
    }
    fn list_paused_by_restart(&self, limit: f64) -> Result<Vec<Task>, AppError> {
        TaskManager::list_paused_by_restart(self, Some(limit)).map_err(Error::into_app)
    }
    fn list_tasks(&self, chat_id: &str, limit: f64) -> Result<Vec<Task>, AppError> {
        TaskManager::list_tasks(self, chat_id, Some(limit)).map_err(Error::into_app)
    }
    fn get_status(&self, id: &str) -> Result<Option<Task>, AppError> {
        TaskManager::get_status(self, id).map_err(Error::into_app)
    }
    fn has_active_foreground_tasks(&self) -> Result<bool, AppError> {
        TaskManager::has_active_foreground_tasks(self, &[]).map_err(Error::into_app)
    }
    fn touch(&self, id: &str) -> Result<(), AppError> {
        TaskManager::touch(self, id).map_err(Error::into_app)
    }
    fn set_verification(&self, id: &str, verdict: &TaskTestVerdict) {
        TaskManager::set_verification(self, id, verdict);
    }
    fn find_lineage_root_id(&self, task_id: &str) -> Option<Result<Option<String>, AppError>> {
        Some(TaskManager::find_lineage_root_id(self, task_id).map_err(Error::into_app))
    }
    fn find_latest_lineage_task(&self, root_id: &str) -> Result<Option<Task>, AppError> {
        TaskManager::find_latest_lineage_task(self, root_id).map_err(Error::into_app)
    }
    fn replay_in_flight(&self, task_id: &str) -> bool {
        sb_goals::tasks::checkpoint_replay::replay_in_flight(self, task_id)
    }
}

/// What the executor asks of the wallet.
pub trait RunWallet {
    /// `typeof manager.reserveIfAffordable === "function"`.
    fn can_reserve(&self) -> bool {
        true
    }
    fn reserve_if_affordable(
        &self,
        estimate_usd: f64,
        source: BudgetSource,
        source_id: Option<&str>,
    ) -> Result<Option<String>, AppError>;
    fn release(&self, reservation_id: &str) -> Result<(), AppError>;
    fn get_task_reservation_usd(&self) -> Result<f64, AppError>;
    fn is_global_exceeded(&self, ignore_reservation_id: Option<&str>) -> Result<bool, AppError>;
    /// `typeof manager.canSpend === "function"`.
    fn answers_can_spend(&self) -> bool {
        true
    }
    fn can_spend(
        &self,
        estimate_usd: f64,
        source: BudgetSource,
        source_id: Option<&str>,
    ) -> Result<bool, AppError>;
    fn record_cost(
        &self,
        cost_usd: f64,
        source: BudgetSource,
        metadata: &CostMetadata,
    ) -> Result<(), AppError>;
}

impl RunWallet for UnifiedBudgetManager {
    fn reserve_if_affordable(
        &self,
        estimate_usd: f64,
        source: BudgetSource,
        source_id: Option<&str>,
    ) -> Result<Option<String>, AppError> {
        Ok(UnifiedBudgetManager::reserve_if_affordable(
            self,
            estimate_usd,
            source,
            source_id,
        ))
    }
    fn release(&self, reservation_id: &str) -> Result<(), AppError> {
        UnifiedBudgetManager::release(self, reservation_id);
        Ok(())
    }
    fn get_task_reservation_usd(&self) -> Result<f64, AppError> {
        UnifiedBudgetManager::get_task_reservation_usd(self)
            .map_err(|e| AppError::new(e.to_string()))
    }
    fn is_global_exceeded(&self, ignore_reservation_id: Option<&str>) -> Result<bool, AppError> {
        UnifiedBudgetManager::is_global_exceeded(
            self,
            BudgetGateOptions {
                ignore_reservation_id,
            },
        )
        .map_err(|e| AppError::new(e.to_string()))
    }
    fn can_spend(
        &self,
        estimate_usd: f64,
        source: BudgetSource,
        source_id: Option<&str>,
    ) -> Result<bool, AppError> {
        UnifiedBudgetManager::can_spend(
            self,
            estimate_usd,
            source,
            source_id,
            BudgetGateOptions {
                ignore_reservation_id: None,
            },
        )
        .map_err(|e| AppError::new(e.to_string()))
    }
    fn record_cost(
        &self,
        cost_usd: f64,
        source: BudgetSource,
        metadata: &CostMetadata,
    ) -> Result<(), AppError> {
        UnifiedBudgetManager::record_cost(self, cost_usd, source, metadata)
            .map_err(|e| AppError::new(e.to_string()))
    }
}

/// Where a task's workspace comes from.
pub trait LeaseSource {
    fn acquire_lease(
        &self,
        request: WorkspaceLeaseRequest,
    ) -> LocalFuture<'static, Result<Rc<dyn WorkspaceLease>, AppError>>;
    fn dispose(&self) -> LocalFuture<'static, Result<(), AppError>>;
}

impl LeaseSource for WorkspaceLeaseManager {
    fn acquire_lease(
        &self,
        request: WorkspaceLeaseRequest,
    ) -> LocalFuture<'static, Result<Rc<dyn WorkspaceLease>, AppError>> {
        let acquiring = WorkspaceLeaseManager::acquire_lease(self, request);
        Box::pin(async move { acquiring.await.map_err(|e| AppError::new(e.to_string())) })
    }
    fn dispose(&self) -> LocalFuture<'static, Result<(), AppError>> {
        let disposing = WorkspaceLeaseManager::dispose(self);
        Box::pin(async move {
            disposing.await;
            Ok(())
        })
    }
}

/// `evaluateSupervisorAdmission`, for a host that has it.
pub trait SupervisorAdmitter {
    fn evaluate_supervisor_admission(
        &self,
        params: SupervisorAdmissionRequest,
    ) -> LocalFuture<'static, Result<SupervisorAdmissionDecision, AppError>>;
}

/// What a host answers from [`IOrchestrator::supervisor_admission`].
pub fn admission_hook(admitter: Rc<dyn SupervisorAdmitter>) -> Rc<dyn Any> {
    Rc::new(admitter)
}

pub(super) fn admitter_of(orchestrator: &dyn IOrchestrator) -> Option<Rc<dyn SupervisorAdmitter>> {
    let hook = orchestrator.supervisor_admission()?;
    hook.downcast::<Rc<dyn SupervisorAdmitter>>()
        .ok()
        .map(|admitter| (*admitter).clone())
}

/// `selectAgentRunner(orchestrator, mode)`.
pub trait RunnerSource {
    fn select(
        &self,
        orchestrator: &Rc<dyn IOrchestrator>,
        mode: RunnerMode,
    ) -> Result<Rc<dyn AgentRunner>, AppError>;
}

/// The runner over the host's own port and clock, built afresh on each call.
pub struct HostRunners;

struct Host<'a>(&'a Rc<dyn IOrchestrator>);

impl AgentCoreHooks for Host<'_> {
    fn get_agent_core_clock(&self) -> Result<Rc<dyn Clock>, AppError> {
        let clock = self.0.get_agent_core_clock()?;
        clock
            .downcast::<Rc<dyn Clock>>()
            .map(|clock| (*clock).clone())
            .map_err(|_| AppError::new("The host's agent-core clock is not a clock"))
    }

    fn create_agent_core_port(&self) -> Result<AgentCorePort, AppError> {
        let port = self.0.create_agent_core_port()?;
        port.downcast::<AgentCorePort>()
            .ok()
            .and_then(Rc::into_inner)
            .ok_or_else(|| AppError::new("The host's agent-core port is not a port"))
    }
}

impl RunnerHostOrchestrator for Host<'_> {
    fn agent_core_hooks(&self) -> Option<&dyn AgentCoreHooks> {
        Some(self)
    }
}

impl RunnerSource for HostRunners {
    fn select(
        &self,
        orchestrator: &Rc<dyn IOrchestrator>,
        mode: RunnerMode,
    ) -> Result<Rc<dyn AgentRunner>, AppError> {
        select_agent_runner(&Host(orchestrator), mode)
    }
}
