//! What the replay tests reach that the class keeps to itself. Test builds only.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolDefinition};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_engine::agent_core::engine::accounting::{
    RecordExecutionTraceParams, RecordPhaseOutcomeParams,
};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_session::agents::orchestrator_session_manager::SessionManager;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::SynthesisParams;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::UsageHandler;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    SupervisorAssignment, SupervisorExecutionStrategy,
};

use super::dependency_setup::AskUserClarification;
use super::{CheckpointParams, Orchestrator, WorkerToolMetadata};
use crate::error::AgentError;
use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
use sb_contracts::goals::types::GoalTree;
use sb_turn::agents::orchestrator_clarification::ClarificationIntervention;
use sb_values::agents::resilience_messages::MessageKey;

impl Orchestrator {
    pub fn provider_usage_for_tests(
        &self,
        provider_name: &str,
        usage: Option<&TokenUsage>,
        on_usage: Option<&UsageHandler>,
        model_id: Option<&str>,
    ) -> Result<(), AppError> {
        self.record_provider_usage(provider_name, usage, on_usage, model_id)
    }

    pub fn execution_trace_for_tests(
        &self,
        params: &RecordExecutionTraceParams,
    ) -> Result<(), AppError> {
        self.record_execution_trace(params)
    }

    pub fn phase_outcome_for_tests(
        &self,
        params: &RecordPhaseOutcomeParams,
    ) -> Result<(), AppError> {
        self.record_phase_outcome(params)
    }

    /// What `registerTool` ends with, for a test that knows the metadata it arrives at.
    pub fn put_tool_for_tests(&self, tool: Rc<dyn ITool>, metadata: WorkerToolMetadata) {
        let definition = ToolDefinition {
            name: tool.name(),
            description: tool.description(),
            input_schema: tool.input_schema(),
        };
        self.tools
            .borrow_mut()
            .replace(definition.name.clone(), tool);
        self.tool_metadata_by_name
            .borrow_mut()
            .replace(definition.name.clone(), metadata);
        let mut definitions = self.tool_definitions.borrow_mut();
        match definitions.iter_mut().find(|d| d.name == definition.name) {
            Some(held) => *held = definition,
            None => definitions.push(definition),
        }
    }

    /// The names of the tool definitions, in order.
    pub fn held_tools_for_tests(&self) -> Vec<String> {
        self.tool_definitions
            .borrow()
            .iter()
            .map(|d| d.name.clone())
            .collect()
    }

    /// The names and metadata held, in order.
    pub fn tool_metadata_for_tests(&self) -> Vec<(String, WorkerToolMetadata)> {
        self.tool_metadata_by_name
            .borrow()
            .iter()
            .map(|(name, metadata)| (name.clone(), metadata.clone()))
            .collect()
    }

    /// How many breaker scopes are held.
    pub fn breaker_scopes_for_tests(&self) -> usize {
        self.tool_consecutive_errors.borrow().len()
    }

    pub fn breaker_scope_names_for_tests(&self) -> Vec<String> {
        self.tool_consecutive_errors
            .borrow()
            .keys()
            .cloned()
            .collect()
    }

    pub fn hold_supervisor_scope_for_tests(
        &self,
        chat_id: &str,
        channel_type: Option<&str>,
        conversation_id: Option<&str>,
    ) -> Result<(), crate::error::AgentError> {
        let scope =
            super::supervisor_admission::supervisor_scope(chat_id, channel_type, conversation_id)?;
        self.active_supervisor_scopes.borrow_mut().insert(scope);
        Ok(())
    }

    /// The scopes a supervisor run holds now.
    pub fn supervisor_scope_names_for_tests(&self) -> Vec<String> {
        self.active_supervisor_scopes
            .borrow()
            .iter()
            .cloned()
            .collect()
    }

    pub fn fixed_strategy_for_tests(
        &self,
        prompt: &str,
        identity_key: &str,
        provider_name: &str,
        model_id: Option<&str>,
        provider: Rc<dyn IAIProvider>,
    ) -> Result<SupervisorExecutionStrategy, AppError> {
        self.build_fixed_supervisor_execution_strategy(
            prompt,
            identity_key,
            provider_name,
            model_id,
            provider,
        )
    }

    pub fn role_prompt_for_tests(
        &self,
        strategy: &SupervisorExecutionStrategy,
        assignment: &SupervisorAssignment,
    ) -> Result<JsString, AppError> {
        self.build_supervisor_role_prompt(strategy, assignment)
    }

    pub async fn synthesize_for_tests(
        self: Rc<Self>,
        params: SynthesisParams,
    ) -> Result<JsString, AppError> {
        self.synthesize_user_facing_response(params).await
    }

    pub async fn save_budget_exceeded_checkpoint_for_tests(
        self: Rc<Self>,
        params: CheckpointParams,
        used: f64,
        budget: f64,
    ) -> Result<(), AppError> {
        self.save_budget_exceeded_checkpoint(params, used, budget)
            .await
    }

    pub async fn save_rolling_checkpoint_for_tests(
        self: Rc<Self>,
        params: CheckpointParams,
    ) -> Result<(), AppError> {
        self.save_rolling_checkpoint(params).await
    }

    /// What the post-setup bootstrap leaves on a chat's session.
    pub fn get_sessions_for_tests(&self, chat_id: &str) -> Value {
        let session = self.session_manager.get_or_create_session(chat_id).unwrap();
        let session = session.borrow();
        let flag = |v: Option<bool>| v.map_or(Value::Null, Value::from);
        let any = |v: &Option<Value>| v.clone().unwrap_or(Value::Null);
        let mut object = Object::new();
        object.insert("delivered", flag(session.post_setup_bootstrap_delivered));
        object.insert("profileKey", any(&session.profile_key));
        object.insert("scope", any(&session.conversation_scope));
        object.insert("mixed", flag(session.mixed_participants));
        object.insert("messages", session.messages.len() as f64);
        Value::Object(object)
    }
}

impl Orchestrator {
    /// The question about Strada.Modules is open for this person in this chat.
    pub fn ask_about_modules_for_tests(&self, chat_id: &str, user_id: &str) {
        self.pending_modules_prompt
            .borrow_mut()
            .insert(super::dependency_setup::setup_prompt_key(chat_id, user_id));
    }

    pub fn session_manager_for_tests(&self) -> Rc<SessionManager> {
        self.session_manager.clone()
    }
}

impl Orchestrator {
    pub async fn clarify_for_tests(
        self: Rc<Self>,
        params: AskUserClarification,
    ) -> Result<ClarificationIntervention, AgentError> {
        self.resolve_ask_user_clarification_intervention(params)
            .await
    }

    pub fn terminal_message_for_tests(
        &self,
        reason: Option<&str>,
        status: Option<TerminalStatus>,
    ) -> Option<MessageKey> {
        self.map_terminal_reason_to_message_key(reason, status)
    }

    pub fn resolve_scope_for_tests(&self, chat_id: &str) -> (String, super::ScopeLabel) {
        self.tool_breaker_scope(chat_id)
    }
}

impl Orchestrator {
    /// Whether the batch's progress signal could be built, as the tool turn asks it.
    pub fn batch_progress_for_tests(&self, calls: &[ToolCall]) -> Result<(), AppError> {
        let text = JsString::from("work");
        self.build_tool_batch_progress_signal(&text, &text, calls, ProgressLanguage::En)
            .map(|_| ())
    }

    pub fn tool_descriptions_for_tests(&self) -> Vec<String> {
        self.tools
            .borrow()
            .values()
            .map(|tool| tool.description())
            .collect()
    }

    pub fn put_goal_tree_for_tests(&self, scope: &str, tree: GoalTree) {
        self.active_goal_trees
            .borrow_mut()
            .insert(scope.to_owned(), tree);
    }

    pub fn routed_chats_for_tests(&self) -> Vec<String> {
        self.last_routing_by_chat.borrow().keys().cloned().collect()
    }
}
