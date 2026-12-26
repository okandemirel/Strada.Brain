//! The visible transcript, what the person last said, and the sends that are recorded.

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::channels::channel_core_interface::SendMarkdownOptions;
use sb_contracts::learning::feedback::response_attribution::ResponseAttribution;
use sb_js::JsString;
use sb_js::json::Value;
use sb_learning::learning::feedback::response_attribution::append_warning_footer_js;
use sb_rt::start;
use sb_values::agents::orchestrator_text_utils::strip_visible_provider_artifacts;

use crate::SessionError;
use crate::agents::message::{Message, assistant, role_is};
use crate::agents::orchestrator_session_manager_last_user::{persons_content, text_of_content};
use crate::agents::orchestrator_session_manager_task_turn::task_turn;

use super::{SessionManager, SessionRef, is_provider_failure_notice};

/// A run's final response: the learned-warning footer and what a channel records it under.
#[derive(Clone, Debug)]
pub struct FinalResponse {
    pub footer: String,
    pub response_attribution: ResponseAttribution,
}

impl SessionManager {
    pub fn get_visible_transcript(&self, session: &SessionRef) -> Vec<Message> {
        Self::ensure_visible_messages(&mut session.borrow_mut()).clone()
    }

    fn append_visible(session: &SessionRef, message: Message) {
        let session = &mut *session.borrow_mut();
        session.messages.push(message.clone());
        Self::ensure_visible_messages(session).push(message);
    }

    pub fn append_visible_user_message(&self, session: &SessionRef, content: impl Into<Value>) {
        Self::append_visible(session, task_turn(content));
    }

    pub fn append_visible_assistant_message(&self, session: &SessionRef, content: &JsString) {
        let sanitized = strip_visible_provider_artifacts(content);
        Self::append_visible(session, assistant(sanitized));
    }

    /// The person's last turn, past the system's; a string or a list of blocks.
    pub fn extract_last_user_content(
        &self,
        session: &SessionRef,
    ) -> Result<Option<Value>, SessionError> {
        let messages = session.borrow().messages.clone();
        for message in messages.iter().rev() {
            // A provider-failure notice is not what the user last said.
            if !role_is(message, "user") || is_provider_failure_notice(message) {
                continue;
            }
            if let Some(content) = persons_content(message)?
                && !matches!(content, Value::Null)
            {
                return Ok(Some(content));
            }
        }
        Ok(None)
    }

    pub fn extract_last_user_message(
        &self,
        session: &SessionRef,
    ) -> Result<JsString, SessionError> {
        let content = self.extract_last_user_content(session)?;
        Ok(text_of_content(content.as_ref())?)
    }

    pub async fn send_visible_assistant_text(
        &self,
        chat_id: &str,
        session: &SessionRef,
        content: &JsString,
    ) -> Result<(), SessionError> {
        let sanitized = strip_visible_provider_artifacts(content);
        self.append_visible_assistant_message(session, &sanitized);
        let (channel, chat_id) = (self.deps.channel.clone(), chat_id.to_owned());
        start(async move { channel.send_text(&chat_id, &sanitized).await }).await?;
        Ok(())
    }

    pub async fn send_visible_assistant_markdown(
        &self,
        chat_id: &str,
        session: &SessionRef,
        content: &JsString,
        final_response: Option<FinalResponse>,
    ) -> Result<(), SessionError> {
        let sanitized = strip_visible_provider_artifacts(content);
        self.append_visible_assistant_message(session, &sanitized);
        let (text, options) = match final_response {
            // The footer is for the person: sent, and kept out of the transcript the model reads.
            Some(last) => (
                append_warning_footer_js(&sanitized, &last.footer),
                Some(SendMarkdownOptions {
                    response_attribution: Some(last.response_attribution),
                }),
            ),
            None => (sanitized, None),
        };
        self.send_markdown(chat_id, text, options).await
    }

    /// `await channel.sendMarkdown(...)`.
    async fn send_markdown(
        &self,
        chat_id: &str,
        text: JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), SessionError> {
        let (channel, chat_id) = (self.deps.channel.clone(), chat_id.to_owned());
        start(async move { channel.send_markdown(&chat_id, &text, options).await }).await?;
        Ok(())
    }

    /// A transient system notice: a system pill where the channel has one, never recorded.
    pub async fn send_visible_assistant_notice(
        &self,
        chat_id: &str,
        _session: &SessionRef,
        content: &JsString,
    ) -> Result<(), SessionError> {
        let sanitized = strip_visible_provider_artifacts(content);
        let channel = self.deps.channel.clone();
        let (chat, text) = (chat_id.to_owned(), sanitized.clone());
        // Whether there is such a send is known at the call, which starts it.
        let has_pill = Rc::new(Cell::new(false));
        let found = has_pill.clone();
        let pill = start(async move {
            match channel.send_system_message(&chat, &text) {
                Some(sent) => {
                    found.set(true);
                    sent.await
                }
                None => Ok(()),
            }
        });
        if has_pill.get() {
            pill.await?;
            return Ok(());
        }
        self.send_markdown(chat_id, sanitized, None).await
    }
}
