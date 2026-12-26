//! The visible transcript, what the person last said, and the sends that are recorded.

use sb_contracts::channels::channel_core_interface::SendMarkdownOptions;
use sb_contracts::learning::feedback::response_attribution::ResponseAttribution;
use sb_js::JsString;
use sb_js::json::Value;
use sb_learning::learning::feedback::response_attribution::append_warning_footer_js;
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
        session
            .borrow_mut()
            .visible_messages
            .get_or_insert_default()
            .clone()
    }

    fn append_visible(session: &SessionRef, message: Message) {
        let session = &mut *session.borrow_mut();
        session.messages.push(message.clone());
        session
            .visible_messages
            .get_or_insert_default()
            .push(message);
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
        self.deps.channel.send_text(chat_id, &sanitized).await?;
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
        let Some(last) = final_response else {
            self.deps
                .channel
                .send_markdown(chat_id, &sanitized, None)
                .await?;
            return Ok(());
        };
        // The footer is for the person: sent, and kept out of the transcript the model reads.
        let options = SendMarkdownOptions {
            response_attribution: Some(last.response_attribution),
        };
        let text = append_warning_footer_js(&sanitized, &last.footer);
        self.deps
            .channel
            .send_markdown(chat_id, &text, Some(options))
            .await?;
        Ok(())
    }

    /// A transient system notice: a system pill where the channel has one, never recorded.
    pub async fn send_visible_assistant_notice(
        &self,
        chat_id: &str,
        content: &JsString,
    ) -> Result<(), SessionError> {
        let sanitized = strip_visible_provider_artifacts(content);
        if let Some(sent) = self.deps.channel.send_system_message(chat_id, &sanitized) {
            sent.await?;
            return Ok(());
        }
        self.deps
            .channel
            .send_markdown(chat_id, &sanitized, None)
            .await?;
        Ok(())
    }
}
