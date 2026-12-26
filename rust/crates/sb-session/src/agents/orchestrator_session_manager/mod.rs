//! `agents/orchestrator-session-manager.ts`: the lifecycle of sessions, their visible transcript
//! and what keeps them.

mod codec;
mod disk_repository;
mod interaction_texts;
mod memory_persistence;
#[cfg(test)]
mod shell_patterns_test;
mod shell_write_inference;
mod store;
mod visible_messaging;
mod write_rejection;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hashlink::{LinkedHashMap, LinkedHashSet};
use sb_config::config::config_types::types::memory::ReRetrievalConfig;
use sb_contracts::agents::providers::provider_core_interface::ConversationMessage;
use sb_contracts::channels::channel_core_interface::IChannelSender;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::goals::types::GoalTree;
use sb_contracts::memory::manager::IMemoryManager;
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::Value;
use sb_js::{JsError, JsString};
use sb_rt::{Emit, Task, TimerHandle};
use sb_verify::agents::autonomy::execution_journal::ExecutionJournalSnapshot;
use sb_verify::agents::autonomy::interaction_policy::InteractionGateState;

use crate::SessionError;
use crate::agents::memory_refresher::InsightSource;
use crate::agents::message::{Message, to_contract};

pub use interaction_texts::{
    build_provider_failure_notice, format_plan_review_message, is_provider_failure_notice,
    replace_provider_failure_notice,
};
pub use visible_messaging::FinalResponse;

#[cfg(any(test, feature = "test-hooks"))]
pub use store::reset_session_persistence_notices;

/// One chat's conversation and what goes with it.
#[derive(Clone, Debug, Default)]
pub struct Session {
    pub messages: Vec<Message>,
    pub visible_messages: Option<Vec<Message>>,
    /// Epoch milliseconds; NaN is an invalid date.
    pub last_activity: f64,
    /// A restored file can hold any value here.
    pub conversation_scope: Option<Value>,
    pub profile_key: Option<Value>,
    pub mixed_participants: Option<bool>,
    /// The person this chat's stored conversation belongs to.
    pub memory_owner_id: Option<String>,
    pub post_setup_bootstrap_delivered: Option<bool>,
    pub last_journal_snapshot: Option<Value>,
    /// Cross-task tally of reflection overrides.
    pub reflection_override_count: Option<f64>,
    /// Rolling summary of compaction, appended to the system prompt at call time.
    pub compaction_summary: Option<JsString>,
    /// The provider's own count of the last call's input tokens.
    pub last_input_tokens: Option<f64>,
    /// Self-managed write rejections already reported for this session.
    pub consumed_write_rejections: Option<Vec<JsString>>,
}

/// A session as its callers share it.
pub type SessionRef = Rc<RefCell<Session>>;

/// `interactionPolicy.get`.
pub trait InteractionPolicy {
    fn get(&self, chat_id: &str) -> Option<InteractionGateState>;
}

/// `sessionSummarizer.summarizeAndUpdateProfile`, whose answer nobody here reads.
pub trait SessionSummarizer {
    /// The future runs on its own: it borrows nothing.
    fn summarize_and_update_profile(
        &self,
        chat_id: String,
        messages: Vec<ConversationMessage>,
    ) -> LocalFuture<'static, Result<(), AppError>>;
}

impl SessionSummarizer for sb_memory::memory::unified::session_summarizer::SessionSummarizer {
    fn summarize_and_update_profile(
        &self,
        chat_id: String,
        messages: Vec<ConversationMessage>,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let summarizer = self.clone();
        Box::pin(async move {
            summarizer
                .summarize_and_update_profile(chat_id, messages)
                .await;
            Ok(())
        })
    }
}

/// `taskExecutionStore.updateExecutionSnapshot`.
pub trait TaskExecutionStore {
    fn update_execution_snapshot(
        &self,
        scope_key: &str,
        snapshot: &ExecutionJournalSnapshot,
    ) -> Result<(), AppError>;
}

impl TaskExecutionStore for sb_memory::memory::unified::task_execution_store::TaskExecutionStore {
    fn update_execution_snapshot(
        &self,
        scope_key: &str,
        snapshot: &ExecutionJournalSnapshot,
    ) -> Result<(), AppError> {
        let text = |t: &Option<JsString>| t.as_ref().map(JsString::to_string_lossy);
        let snapshot = sb_memory::memory::unified::task_execution_store::TaskExecutionSnapshot {
            branch_summary: text(&snapshot.branch_summary),
            verifier_summary: text(&snapshot.verifier_summary),
            learned_insights: Some(snapshot.learned_insights.clone()),
        };
        self.update_execution_snapshot(scope_key, &snapshot)
            .map(|_| ())
            .map_err(|error| AppError::new(error.to_string()))
    }
}

/// The collaborators a session manager needs.
#[derive(Clone)]
pub struct SessionManagerDeps {
    pub channel: Rc<dyn IChannelSender>,
    pub interaction_policy: Rc<dyn InteractionPolicy>,
    pub active_goal_trees: Rc<RefCell<LinkedHashMap<String, GoalTree>>>,
    pub pending_resume_trees: Rc<RefCell<LinkedHashMap<String, Vec<GoalTree>>>>,
    pub memory_manager: Option<Rc<dyn IMemoryManager>>,
    pub session_summarizer: Option<Rc<dyn SessionSummarizer>>,
    pub re_retrieval_config: Option<ReRetrievalConfig>,
    pub embedding_provider: Option<Rc<dyn IEmbeddingProvider>>,
    pub rag_pipeline: Option<Rc<dyn IRAGPipeline>>,
    pub instinct_retriever: Option<Rc<dyn InsightSource>>,
    pub event_emitter: Option<Rc<dyn Emit<LearningEvent>>>,
    pub task_execution_store: Option<Rc<dyn TaskExecutionStore>>,
    pub sessions_dir: Option<String>,
}

type Write = Task<Result<(), SessionError>>;

pub struct SessionManager {
    /// In the order of the original's `Map`: the least recently used first.
    pub sessions: RefCell<LinkedHashMap<String, SessionRef>>,
    /// The chats mid-run; the orchestrator fills it.
    pub session_locks: RefCell<LinkedHashMap<String, Task<()>>>,
    last_persist_time: RefCell<LinkedHashMap<String, f64>>,
    /// Session writes not yet settled.
    pending_writes: RefCell<LinkedHashSet<u64>>,
    writes: RefCell<LinkedHashMap<u64, Write>>,
    next_write: Cell<u64>,
    deps: SessionManagerDeps,
    cleanup_timer: RefCell<Option<TimerHandle>>,
}

/// What `toContract` makes of the messages a collaborator reads.
pub(super) fn contract_messages(messages: &[Message]) -> Vec<ConversationMessage> {
    messages.iter().map(|m| to_contract(m)).collect()
}

/// The result of a pure step as the errors here carry it.
pub(super) fn js<T>(result: Result<T, JsError>) -> Result<T, SessionError> {
    result.map_err(SessionError::from)
}
