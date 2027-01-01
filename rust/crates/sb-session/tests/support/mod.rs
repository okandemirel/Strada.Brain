//! What the session tests share: messages from JSON, and silent collaborators.

#![allow(dead_code)]

pub mod found;
pub mod journal;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_session::agents::message::Message;
use sb_session::agents::orchestrator_session_manager::{
    InteractionPolicy, SessionManager, SessionManagerDeps,
};
use sb_verify::agents::autonomy::interaction_policy::InteractionGateState;

pub fn message(value: &Value) -> Message {
    Rc::new(value.as_object().expect("a message object").clone())
}

pub fn messages(value: &Value) -> Vec<Message> {
    value
        .as_array()
        .expect("a list of messages")
        .iter()
        .map(message)
        .collect()
}

pub fn parse(text: &str) -> Value {
    json::parse(text).expect("test JSON")
}

pub fn listed(messages: &[Message]) -> Value {
    Value::Array(
        messages
            .iter()
            .map(|m| Value::Object((**m).clone()))
            .collect(),
    )
}

/// An object from the members that are there, as `JSON.stringify` leaves out the others.
pub fn object(members: Vec<(&str, Option<Value>)>) -> Value {
    Value::Object(
        members
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| (k, v)))
            .collect(),
    )
}

pub fn text(value: &JsString) -> Value {
    Value::String(value.clone())
}

/// What a channel was asked to send.
#[derive(Default)]
pub struct Channel {
    pub sent: RefCell<Vec<(String, JsString)>>,
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Channel {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.sent
            .borrow_mut()
            .push((format!("text:{chat_id}"), text.clone()));
        Ok(())
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.sent
            .borrow_mut()
            .push((format!("markdown:{chat_id}"), markdown.clone()));
        Ok(())
    }
}

#[derive(Default)]
pub struct Policy(pub Option<InteractionGateState>);

impl InteractionPolicy for Policy {
    fn get(&self, _chat_id: &str) -> Option<InteractionGateState> {
        self.0.clone()
    }
}

/// Collaborators that are all absent or silent.
pub fn deps() -> SessionManagerDeps {
    SessionManagerDeps {
        channel: Rc::new(Channel::default()),
        interaction_policy: Rc::new(Policy::default()),
        active_goal_trees: Rc::default(),
        pending_resume_trees: Rc::default(),
        memory_manager: None,
        session_summarizer: None,
        re_retrieval_config: None,
        embedding_provider: None,
        rag_pipeline: None,
        instinct_retriever: None,
        event_emitter: None,
        task_execution_store: None,
        sessions_dir: None,
    }
}

pub fn manager(deps: SessionManagerDeps) -> Rc<SessionManager> {
    SessionManager::new(deps).expect("a manager")
}

/// A memory manager that stores conversations after `store_delay_ms` and answers `retrieve`
/// through the real retrieval filter over `entries`.
#[derive(Default)]
pub struct MemoryStub {
    pub store_delay_ms: std::cell::Cell<f64>,
    pub stored: RefCell<Vec<String>>,
    pub entries: Vec<(
        sb_memory::memory::retrieval_filters::FilterableEntry,
        sb_contracts::memory::entry::MemoryEntry,
    )>,
    /// The `scope` of each `retrieve`.
    pub scopes: RefCell<Vec<Option<sb_contracts::memory::entry::MemoryScope>>>,
}

mod memory_stub {
    use super::MemoryStub;
    use sb_contracts::AppError;
    use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
    use sb_contracts::memory::entry::{ConversationMemoryEntry, MemoryEntry, NewMemoryEntry};
    use sb_contracts::memory::manager::*;
    use sb_contracts::memory::query::*;
    use sb_js::JsString;
    use sb_js::json::Object;
    use sb_memory::memory::retrieval_filters::{matches_retrieval_filters, to_retrieval_filters};

    fn unused<T>() -> Result<T, AppError> {
        Err(AppError::new("not part of this test"))
    }

    #[async_trait::async_trait(?Send)]
    impl IMemoryManager for MemoryStub {
        async fn initialize(&self) -> Result<MemoryResult<()>, AppError> {
            unused()
        }
        async fn shutdown(&self) -> Result<MemoryResult<()>, AppError> {
            unused()
        }
        async fn cache_analysis(
            &self,
            _: StradaProjectAnalysis,
            _: &str,
            _: Option<CacheAnalysisOptions>,
        ) -> Result<MemoryResult<()>, AppError> {
            unused()
        }
        async fn get_cached_analysis(
            &self,
            _: &str,
            _: Option<f64>,
        ) -> Result<MemoryResult<Option<StradaProjectAnalysis>>, AppError> {
            unused()
        }
        async fn invalidate_analysis(&self, _: &str) -> Result<MemoryResult<()>, AppError> {
            unused()
        }
        async fn store_conversation(
            &self,
            chat_id: &str,
            _: &JsString,
            _: Option<StoreConversationOptions>,
        ) -> Result<MemoryResult<String>, AppError> {
            sb_rt::sleep(self.store_delay_ms.get()).await;
            self.stored.borrow_mut().push(chat_id.to_owned());
            Ok(Ok(String::new()))
        }
        async fn get_chat_history(
            &self,
            _: &str,
            _: Option<ChatHistoryOptions>,
        ) -> Result<MemoryResult<Vec<ConversationMemoryEntry>>, AppError> {
            unused()
        }
        async fn store_note(
            &self,
            _: &JsString,
            _: Option<StoreNoteOptions>,
        ) -> Result<MemoryResult<String>, AppError> {
            unused()
        }
        async fn store_error(
            &self,
            _: &AppError,
            _: StoreErrorContext,
            _: Option<StoreErrorOptions>,
        ) -> Result<MemoryResult<String>, AppError> {
            unused()
        }
        async fn resolve_error(&self, _: &str, _: &JsString) -> Result<MemoryResult<()>, AppError> {
            unused()
        }
        async fn store_entry(
            &self,
            _: NewMemoryEntry,
        ) -> Result<MemoryResult<MemoryEntry>, AppError> {
            unused()
        }
        async fn get_entry(&self, _: &str) -> Result<MemoryResult<Option<MemoryEntry>>, AppError> {
            unused()
        }
        async fn update_entry(
            &self,
            _: &str,
            _: Object,
        ) -> Result<MemoryResult<MemoryEntry>, AppError> {
            unused()
        }
        async fn delete_entry(&self, _: &str) -> Result<MemoryResult<bool>, AppError> {
            unused()
        }
        async fn retrieve(
            &self,
            options: RetrievalOptions,
        ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
            self.scopes.borrow_mut().push(options.base.scope.clone());
            let filters = to_retrieval_filters(&options);
            let mut found = Vec::new();
            for (filterable, entry) in &self.entries {
                if matches_retrieval_filters(filterable, &filters, None)? {
                    found.push(RetrievalResult {
                        entry: entry.clone(),
                        score: 0.9,
                        match_reason: None,
                        matched_terms: None,
                    });
                }
            }
            Ok(Ok(found))
        }
        async fn retrieve_paginated(
            &self,
            _: RetrievalOptions,
            _: Pagination,
        ) -> Result<MemoryResult<PaginatedRetrievalResult>, AppError> {
            unused()
        }
        async fn retrieve_semantic(
            &self,
            _: &JsString,
            _: Option<SemanticSearchOptions>,
        ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
            unused()
        }
        async fn retrieve_from_chat(
            &self,
            _: &str,
            _: Option<ChatSearchOptions>,
        ) -> Result<MemoryResult<Vec<RetrievalResult<ConversationMemoryEntry>>>, AppError> {
            unused()
        }
        async fn archive_old_entries(&self, _: f64) -> Result<MemoryResult<f64>, AppError> {
            unused()
        }
        async fn compact(&self) -> Result<MemoryResult<Compaction>, AppError> {
            unused()
        }
        fn get_stats(&self) -> Result<MemoryStats, AppError> {
            unused()
        }
        fn get_health(&self) -> Result<MemoryHealth, AppError> {
            unused()
        }
        async fn export(&self, _: Option<ExportOptions>) -> Result<MemoryResult<Object>, AppError> {
            unused()
        }
        async fn import(&self, _: Object) -> Result<MemoryResult<f64>, AppError> {
            unused()
        }
    }
}

/// The process's logger, writing into a directory that lives as long as the test binary.
pub fn logger(level: &str) {
    static LOGS: std::sync::OnceLock<sb_replay::TempDir> = std::sync::OnceLock::new();
    let dir = LOGS.get_or_init(|| sb_replay::TempDir::new().expect("a directory"));
    sb_log::create_logger(level, &format!("{}/test.log", dir.path())).expect("a logger");
}

/// `json` with the folder `dir` written `$D`, as the recording writes it: what is under it with
/// `/`.
pub fn masked_dir(json: &str, dir: &str) -> String {
    // A JSON text doubles each `\` of a Windows path.
    let out = json.replace(&dir.replace('\\', "\\\\"), "$D");
    if !cfg!(windows) {
        return out;
    }
    let mut parts = out.split("$D");
    let mut shown = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (path, rest) = match part.split_once('"') {
            Some((path, rest)) => (path, Some(rest)),
            None => (part, None),
        };
        shown.push_str("$D");
        shown.push_str(&path.replace("\\\\", "/"));
        if let Some(rest) = rest {
            shown.push('"');
            shown.push_str(rest);
        }
    }
    shown
}
