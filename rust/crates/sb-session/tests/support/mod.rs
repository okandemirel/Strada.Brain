//! What the session tests share: messages from JSON, and silent collaborators.

#![allow(dead_code)]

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
    Value::Array(messages.iter().map(|m| Value::Object((**m).clone())).collect())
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
