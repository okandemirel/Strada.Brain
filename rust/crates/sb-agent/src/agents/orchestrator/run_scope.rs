//! The task scope of a run, and the state kept per run.

use std::future::Future;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::learning::feedback::response_attribution::RunResponse;
use sb_engine::agent_core::engine::engine_deps::ToolExecutionMode;
use sb_kernel::agent_core::engine::instinct_scope::instinct_scope_key;
use sb_learning::learning::feedback::response_attribution::{
    RunResponseParams, RunWarning, build_run_response,
};

use sb_providers::agents::providers::chat_scope::ChatContext;
use sb_providers::agents::providers::selection::conversation_hold::{
    SelectionRun, with_selection_conversation,
};
use sb_turn::agents::orchestrator_write_gate::{ChatWorkContext, with_chat_work};

use super::Orchestrator;
use super::tool_breaker::ScopeLabel;
use crate::error::AgentError;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskExecutionContext {
    pub chat_id: String,
    pub conversation_id: Option<String>,
    pub user_id: Option<String>,
    pub identity_key: Option<String>,
    pub task_run_id: Option<String>,
    /// The run is a person's message being answered on the spot.
    pub answering: Option<bool>,
    pub delegated: Option<bool>,
}

impl ChatContext for TaskExecutionContext {
    fn chat_id(&self) -> &str {
        &self.chat_id
    }
}

/// Run-scoped keys hang off the chat id with a NUL, so cleanup can sweep them by chat.
fn scope_key(chat_id: &str, task_run_id: &str) -> String {
    format!("{chat_id}\u{0}{task_run_id}")
}

impl Orchestrator {
    pub async fn with_task_execution_context<T, F>(
        self: Rc<Self>,
        context: TaskExecutionContext,
        run: impl FnOnce() -> F + 'static,
    ) -> Result<T, AgentError>
    where
        T: Clone + 'static,
        F: Future<Output = Result<T, AgentError>> + 'static,
    {
        let task_run_id = context.task_run_id.clone().filter(|id| !id.is_empty());
        let run_key = task_run_id
            .as_ref()
            .map(|id| scope_key(&context.chat_id, id));
        if let Some(key) = &run_key {
            let mut scopes = self.active_run_scopes.borrow_mut();
            let open = scopes.get(key).copied().unwrap_or(0) + 1;
            scopes.replace(key.clone(), open);
        }
        let result = self.run_in_context(&context, run).await;
        if let (Some(key), Some(task_run_id)) = (run_key, task_run_id) {
            let remaining = self
                .active_run_scopes
                .borrow()
                .get(&key)
                .copied()
                .unwrap_or(1)
                - 1;
            if remaining > 0 {
                self.active_run_scopes.borrow_mut().replace(key, remaining);
            } else {
                self.active_run_scopes.borrow_mut().remove(&key);
                self.release_run_scoped_state(&context.chat_id, &task_run_id);
            }
        }
        result
    }

    /// `await taskContext.run(context, () => withSelectionConversation(..withChatWork(..)))`.
    async fn run_in_context<T, F>(
        self: &Rc<Self>,
        context: &TaskExecutionContext,
        run: impl FnOnce() -> F + 'static,
    ) -> Result<T, AgentError>
    where
        T: Clone + 'static,
        F: Future<Output = Result<T, AgentError>> + 'static,
    {
        let selection = SelectionRun {
            chat_id: context.chat_id.clone(),
            conversation_id: context.conversation_id.clone(),
            task_run_id: context.task_run_id.clone(),
            delegated: context.delegated,
        };
        let work = ChatWorkContext {
            chat_id: context.chat_id.clone(),
            user_id: context.user_id.clone(),
            task_run_id: context.task_run_id.clone(),
            identity_key: context.identity_key.clone(),
            answering: context.answering == Some(true),
        };
        let started = self.task_context.run(context.clone(), || {
            with_selection_conversation(selection, || {
                let host = self.chat_write_host()?;
                let chat_work = host.chat_work.clone();
                with_chat_work(&chat_work, host, work, run).map_err(AgentError::from)
            })
        });
        started?.await
    }

    /// Drops what one task run keyed by its run id once the run is over.
    fn release_run_scoped_state(&self, chat_id: &str, task_run_id: &str) {
        let key = scope_key(chat_id, task_run_id);
        let breakers = self.tool_consecutive_errors.borrow_mut().remove(&key);
        drop(breakers);
        self.ask_user_block_counts.borrow_mut().remove(&key);
        self.runtime_artifact_matches
            .borrow_mut()
            .delete(task_run_id);
    }

    pub fn get_task_execution_context(&self) -> Option<Rc<TaskExecutionContext>> {
        self.task_context.get_store()
    }

    pub fn resolve_task_run_id(
        &self,
        chat_id: Option<&str>,
        explicit_task_run_id: Option<&str>,
    ) -> Option<String> {
        if let Some(explicit) = explicit_task_run_id.filter(|id| !id.is_empty()) {
            return Some(explicit.to_owned());
        }
        let scoped = self.get_task_execution_context()?;
        let run = scoped.task_run_id.as_ref().filter(|id| !id.is_empty())?;
        match chat_id.filter(|c| !c.is_empty()) {
            Some(chat) if chat != scoped.chat_id => None,
            _ => Some(run.clone()),
        }
    }

    /// The scope a per-run counter belongs to: the active task run when there is one, else the
    /// conversation.
    pub fn run_scope(&self, chat_id: &str) -> (String, ScopeLabel) {
        match self.resolve_task_run_id(Some(chat_id), None) {
            Some(run) => (scope_key(chat_id, &run), ScopeLabel::Run),
            None => (chat_id.to_owned(), ScopeLabel::Conversation),
        }
    }
}

impl Orchestrator {
    /// The footer and attribution of this run; `None` where there is nothing to say and no
    /// pipeline to attribute to.
    pub(crate) fn build_run_response(
        &self,
        chat_id: &str,
    ) -> Result<Option<RunResponse>, AppError> {
        let context = self.get_task_execution_context();
        let run_id = context.as_ref().and_then(|c| c.task_run_id.clone());
        let key = instinct_scope_key(chat_id, run_id.as_deref());
        let instinct_ids = self
            .current_session_instinct_ids
            .borrow()
            .get(&key)
            .cloned()
            .unwrap_or_default();
        let warnings = self
            .run_warnings
            .borrow()
            .get(&key)
            .cloned()
            .unwrap_or_default();
        let response = build_run_response(RunResponseParams {
            instinct_ids,
            warnings,
            run_id,
            requester_user_id: context.as_ref().and_then(|c| c.user_id.clone()),
        })
        .map_err(|e| AppError::new(e.to_string()))?;
        Ok((self.learning_pipeline.is_some() || !response.footer.is_empty()).then_some(response))
    }

    /// At a run's teardown: a background run's response is staged for the progress reporter.
    pub(crate) fn settle_run_response(
        &self,
        chat_id: &str,
        tool_exec_mode: ToolExecutionMode,
    ) -> Result<(), AppError> {
        let run_id = self
            .get_task_execution_context()
            .and_then(|c| c.task_run_id.clone());
        let named = run_id.as_deref().filter(|id| !id.is_empty());
        if let Some(run_id) = named
            && tool_exec_mode == ToolExecutionMode::Background
            && let Some(response) = self.build_run_response(chat_id)?
            && let Some(pipeline) = &self.learning_pipeline
        {
            pipeline
                .get_response_attributions()
                .stage_for_run(run_id, response);
        }
        self.run_warnings
            .borrow_mut()
            .remove(&instinct_scope_key(chat_id, run_id.as_deref()));
        Ok(())
    }

    /// Remembers a warn-tier rule that fired in this run, once per rule.
    pub(crate) fn note_run_warning(&self, chat_id: &str, warning: RunWarning) {
        let run_id = self
            .get_task_execution_context()
            .and_then(|c| c.task_run_id.clone());
        let key = instinct_scope_key(chat_id, run_id.as_deref());
        let mut all = self.run_warnings.borrow_mut();
        let mut warnings = all.get(&key).cloned().unwrap_or_default();
        if warnings
            .iter()
            .any(|w| w.instinct_id == warning.instinct_id)
            || warnings.len() >= 20
        {
            return;
        }
        warnings.push(warning);
        all.replace(key, warnings);
        // A tool call outside a run never gets a teardown: the oldest go past a bound.
        while all.len() > 200 {
            all.pop_front();
        }
    }
}
