//! The run's prologue and its task-execution scope.

use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_kernel::agent_core::control::policy::PolicySeed;
use sb_kernel::agent_core::runner::agent_runner::RunnerMode;
use sb_prompt::agents::orchestrator_text_utils::identity::resolve_identity_key;
use sb_rt::start;

use super::budget::build_policy_seed;
use super::port::{EnginePort, TaskExecutionContext};
use super::setup::setup_agent_core_run;
use crate::agent_core::runner::agent_runner::AgentRunResult;
use crate::agent_core::runner::orchestrator_port::{AgentRunSetupInput, RunSetup, SetupPort};

impl EnginePort {
    fn task_context(&self, input: &AgentRunSetupInput) -> Result<TaskExecutionContext, AppError> {
        let store = self.deps.setup_profile_store();
        let identity_key = resolve_identity_key(
            &input.chat_id,
            input.user_id.as_deref(),
            input.conversation_id.as_deref(),
            store.as_deref().map(|s| s.identity_links()),
            Some(&input.channel_type),
        )
        .map_err(|e| AppError::new(e.to_string()))?;
        let task_run_id = input
            .task_run_id
            .as_deref()
            .map(sb_js::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                self.deps
                    .get_task_execution_context()
                    .and_then(|c| c.task_run_id)
                    .filter(|id| !id.is_empty())
            })
            .unwrap_or_else(|| format!("taskrun_{}", self.deps.random_uuid()));
        Ok(TaskExecutionContext {
            chat_id: input.chat_id.clone(),
            conversation_id: input.conversation_id.clone(),
            user_id: input.user_id.clone(),
            identity_key,
            task_run_id,
            delegated: (input.mode == RunnerMode::SupervisorNode).then_some(true),
        })
    }
}

impl SetupPort for EnginePort {
    fn setup_run(
        &self,
        request: AgentRunSetupInput,
    ) -> LocalFuture<'static, Result<RunSetup, AppError>> {
        let deps = self.deps.clone();
        let health = Rc::clone(&self.run_health);
        let adapter = Rc::clone(&self.run_health_adapter);
        let cell = self.cell_handle();
        Box::pin(async move {
            let (setup, run_ctx) =
                start(setup_agent_core_run(deps, request, health, adapter)).await?;
            *cell.borrow_mut() = Some(run_ctx);
            Ok(setup)
        })
    }

    fn with_run_task_context(
        &self,
        input: AgentRunSetupInput,
        run: LocalFuture<'static, Result<AgentRunResult, AppError>>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>> {
        match self.task_context(&input) {
            Ok(context) => self.deps.with_task_execution_context(context, run),
            Err(error) => Box::pin(std::future::ready(Err(error))),
        }
    }

    fn build_policy_seed(&self) -> Result<PolicySeed, AppError> {
        build_policy_seed(&self.deps.budget_deps())
    }
}
