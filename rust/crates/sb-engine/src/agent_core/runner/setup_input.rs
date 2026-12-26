//! `agent-core/runner/setup-input.ts`: the run request as the port's setup reads it.
//! `instinct_owner` travels with `user_id`: setup retrieves instincts for it, and every other
//! identity reader keeps `user_id`.

use super::agent_runner::{AgentRunRequest, RunnerMode};
use super::orchestrator_port::AgentRunSetupInput;

pub fn setup_input_of(request: &AgentRunRequest, mode: RunnerMode) -> AgentRunSetupInput {
    AgentRunSetupInput {
        prompt: request.prompt.clone(),
        chat_id: request.chat_id.clone(),
        channel_type: request.channel_type.clone(),
        user_id: request.user_id.clone(),
        instinct_owner: request.instinct_owner.clone(),
        conversation_id: request.conversation_id.clone(),
        attachments: request.attachments.clone(),
        user_content: request.user_content.clone(),
        mode,
        assigned_provider: request.assigned_provider.clone(),
        assigned_model: request.assigned_model.clone(),
        task_run_id: request.task_run_id.clone(),
        parent_metric_id: request.parent_metric_id.clone(),
        on_usage: request.on_usage.clone(),
        workspace_lease: request.workspace_lease.clone(),
        workspace_lease_retained: request.workspace_lease_retained,
        workspace_policy: request.workspace_policy,
        goal_context: request.goal_context.clone(),
        monitor_scope: request.monitor_scope.clone(),
    }
}
