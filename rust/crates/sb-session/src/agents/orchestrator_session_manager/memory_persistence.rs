//! What goes to memory: conversations, execution snapshots, the refresher and the resume trees.

use std::rc::Rc;

use hashlink::LinkedHashMap;
use hashlink::linked_hash_map::RawEntryMut;

use sb_contracts::AppError;
use sb_contracts::goals::types::GoalTree;
use sb_contracts::memory::manager::StoreConversationOptions;
use sb_js::JsString;
use sb_log::api_key_redaction::redact_sensitive_text_js;
use sb_rt::{date_now, start};
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;

use crate::SessionError;
use crate::agents::log::{self, field};
use crate::agents::memory_refresher::{MemoryRefresher, MemoryRefresherDeps, RefresherIdentity};
use crate::agents::message::{Message, role_is};
use crate::agents::recall_ledger::without_recalled_memory;
use crate::agents::session_memory_transcript::{conversation_transcript, message_text_preview};

use super::{SessionManager, SessionRef, Write};

/// `Map.set`: a key that is there keeps its place.
fn set_keeping_place<V>(map: &mut LinkedHashMap<String, V>, key: &str, value: V) {
    match map.raw_entry_mut().from_key(key) {
        RawEntryMut::Occupied(mut held) => *held.get_mut() = value,
        RawEntryMut::Vacant(slot) => {
            slot.insert(key.to_owned(), value);
        }
    }
}

/// `String(error)`.
fn error_text(error: &AppError) -> String {
    match (error.name.as_str(), error.message.as_str()) {
        ("", message) => message.to_owned(),
        (name, "") => name.to_owned(),
        (name, message) => format!("{name}: {message}"),
    }
}

/// Minimum interval between debounced memory writes of a chat.
const PERSIST_DEBOUNCE_MS: f64 = 5_000.0;

impl SessionManager {
    /// Persist conversation messages to memory. Debounced unless `force`.
    ///
    /// `session` is the one written to disk, resolved now; `None` is the chat's. `owner` is who
    /// the stored conversation belongs to when the caller decides it; `None` is the session's
    /// owner. The write is tracked whether or not the caller awaits it; messages the recalls
    /// cannot be taken out of throw at the call.
    pub fn persist_session_to_memory(
        self: &Rc<Self>,
        chat_id: &str,
        messages: &[Message],
        force: bool,
        session: Option<SessionRef>,
        owner: Option<Option<String>>,
    ) -> Result<Write, SessionError> {
        let session = session.or_else(|| self.sessions.borrow().get(chat_id).cloned());
        let owner = owner.unwrap_or_else(|| {
            session
                .as_ref()
                .and_then(|s| s.borrow().memory_owner_id.clone())
        });
        // Recalled memory is not conversation; storing it again would echo it back.
        let messages = without_recalled_memory(messages)?;
        let stored = start(self.clone().store_session_in_memory(
            chat_id.to_owned(),
            messages,
            force,
            session,
            owner,
        ));
        Ok(self.track_write(stored))
    }

    async fn store_session_in_memory(
        self: Rc<Self>,
        chat_id: String,
        messages: Vec<Message>,
        force: bool,
        session: Option<SessionRef>,
        owner: Option<String>,
    ) -> Result<(), SessionError> {
        // Memory disabled means no persistence at all, the session file included.
        let Some(memory) = self.deps.memory_manager.clone() else {
            return Ok(());
        };
        if messages.len() < 2 {
            return Ok(());
        }

        if !force {
            let now = date_now();
            let last = self
                .last_persist_time
                .borrow()
                .get(&chat_id)
                .copied()
                .unwrap_or(0.0);
            if now - last < PERSIST_DEBOUNCE_MS {
                return Ok(());
            }
            set_keeping_place(&mut self.last_persist_time.borrow_mut(), &chat_id, now);
        }

        let stored: Result<(), SessionError> = async {
            let summary = conversation_transcript(&messages)?;
            if summary.is_empty() {
                return Ok(());
            }
            // Strip leaked keys before persisting.
            let sanitized = redact_sensitive_text_js(&summary)?;
            let user = messages.iter().find(|m| role_is(m, "user"));
            let assistant = messages.iter().rev().find(|m| role_is(m, "assistant"));
            let options = StoreConversationOptions {
                user_message: message_text_preview(user)?,
                assistant_message: message_text_preview(assistant)?,
                user_id: owner.filter(|o| !o.is_empty()),
                ..Default::default()
            };
            let (chat, store) = (chat_id.clone(), memory.clone());
            let result = start(async move {
                store
                    .store_conversation(&chat, &sanitized, Some(options))
                    .await
            })
            .await?;
            if let Err(error) = result {
                log::warn(
                    "Memory storeConversation failed",
                    [
                        field("chatId", chat_id.as_str()),
                        field("error", error_text(&error)),
                    ],
                )?;
            }
            Ok(())
        }
        .await;
        if let Err(error) = stored {
            let message = match &error {
                SessionError::Collaborator(error) => error.message.clone(),
                other => other.to_string(),
            };
            log::warn(
                "Memory persistence failed",
                [field("chatId", chat_id.as_str()), field("error", message)],
            )?;
        }

        // Not awaited by the run; `dispose` waits for it.
        if let Some(session) = &session {
            self.persist_session_to_disk_in_background(&chat_id, session);
        }
        Ok(())
    }

    pub fn persist_execution_memory(
        &self,
        scope_key: &str,
        journal: &ExecutionJournal,
    ) -> Result<(), SessionError> {
        let Some(store) = &self.deps.task_execution_store else {
            return Ok(());
        };
        if let Err(error) = store.update_execution_snapshot(scope_key, &journal.snapshot()) {
            log::warn(
                "Execution memory persistence failed",
                [field("scopeKey", scope_key), field("error", error.message)],
            )?;
        }
        Ok(())
    }

    /// A refresher when re-retrieval is enabled, seeded with what was already injected.
    pub fn create_memory_refresher(
        &self,
        initial_content_hashes: &[JsString],
        chat_id: Option<String>,
        identity: Option<&RefresherIdentity>,
    ) -> Option<MemoryRefresher> {
        let config = self
            .deps
            .re_retrieval_config
            .clone()
            .filter(|c| c.enabled)?;
        let identity = identity.cloned().unwrap_or_default();
        let refresher = MemoryRefresher::new(
            config,
            MemoryRefresherDeps {
                chat_id,
                user_id: identity.user_id.filter(|v| !v.is_empty()),
                instinct_owner: identity.instinct_owner,
                project_id: identity.project_id.filter(|v| !v.is_empty()),
                memory_manager: self.deps.memory_manager.clone(),
                rag_pipeline: self.deps.rag_pipeline.clone(),
                instinct_retriever: self.deps.instinct_retriever.clone(),
                embedding_provider: self.deps.embedding_provider.clone(),
                event_bus: self.deps.event_emitter.clone(),
            },
        );
        if !initial_content_hashes.is_empty() {
            refresher.seed_content_hashes(initial_content_hashes);
        }
        Some(refresher)
    }

    /// Put trees back after a message that was neither "resume" nor "discard".
    pub fn restore_pending_resume_trees(&self, conversation_scope: &str, trees: Vec<GoalTree>) {
        if trees.is_empty() {
            return;
        }
        let mut pending = self.deps.pending_resume_trees.borrow_mut();
        let mut all = trees;
        if let Some(existing) = pending.get(conversation_scope) {
            let others: Vec<GoalTree> = existing
                .iter()
                .filter(|t| !all.iter().any(|p| p.root_id == t.root_id))
                .cloned()
                .collect();
            all.extend(others);
        }
        set_keeping_place(&mut pending, conversation_scope, all);
    }

    pub fn take_pending_resume_trees(
        &self,
        conversation_scope: &str,
        chat_id: &str,
    ) -> Vec<GoalTree> {
        let mut pending = self.deps.pending_resume_trees.borrow_mut();
        let mut take = |key: &str| {
            if pending.get(key).is_some_and(|t| !t.is_empty()) {
                pending.remove(key)
            } else {
                None
            }
        };
        take(conversation_scope)
            .or_else(|| {
                (conversation_scope != chat_id)
                    .then(|| take(chat_id))
                    .flatten()
            })
            .unwrap_or_default()
    }
}
