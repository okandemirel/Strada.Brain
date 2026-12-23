//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct ResponseAttribution {
    pub instinct_ids: Vec<String>,
    pub warned_rules: Vec<crate::learning_feedback_response_attribution::WarnedRule>,
    pub run_id: Option<String>,
    pub requester_user_id: Option<String>,
}

#[derive(Clone)]
pub enum ResponseFeedbackPortReactType {
    ThumbsUp,
    ThumbsDown,
}

#[derive(Clone)]
pub enum ResponseFeedbackPortReactSource {
    Reaction,
    Button,
}

#[async_trait::async_trait(?Send)]
pub trait ResponseFeedbackPort {
    fn record_response(
        &self,
        chat_id: String,
        message_ref: String,
        attribution: crate::learning_feedback_response_attribution::ResponseAttribution,
    ) -> Result<(), crate::AppError>;
    fn react(
        &self,
        r#type: crate::learning_feedback_response_attribution::ResponseFeedbackPortReactType,
        target: crate::learning_feedback_response_attribution::ReactionTarget,
        user_id: Option<String>,
        source: crate::learning_feedback_response_attribution::ResponseFeedbackPortReactSource,
    ) -> Result<bool, crate::AppError>;
}

#[derive(Clone)]
pub struct RunResponse {
    pub attribution: crate::learning_feedback_response_attribution::ResponseAttribution,
    pub footer: String,
}

#[derive(Clone)]
pub struct ReactionTarget {
    pub chat_id: String,
    pub message_ref: Option<String>,
}

#[derive(Clone)]
pub struct WarnedRule {
    pub instinct_id: String,
    pub tool_name: String,
}
