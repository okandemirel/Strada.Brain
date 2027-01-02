//! The attribution declarations of `learning/feedback/response-attribution.ts`.

use sb_js::JsString;

use crate::str_union::str_union;

str_union!(ReactionType {
    ThumbsUp = "thumbs_up",
    ThumbsDown = "thumbs_down",
});
str_union!(ReactionSource {
    Reaction = "reaction",
    Button = "button",
});

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WarnedRule {
    pub instinct_id: String,
    pub tool_name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResponseAttribution {
    pub instinct_ids: Vec<String>,
    pub warned_rules: Vec<WarnedRule>,
    pub run_id: Option<String>,
    pub requester_user_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunResponse {
    pub attribution: ResponseAttribution,
    pub footer: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReactionTarget {
    pub chat_id: String,
    pub message_ref: Option<JsString>,
}

pub trait ResponseFeedbackPort {
    fn record_response(&self, chat_id: &str, message_ref: &str, attribution: ResponseAttribution);
    fn react(
        &self,
        r#type: ReactionType,
        target: ReactionTarget,
        user_id: Option<&str>,
        source: ReactionSource,
    ) -> bool;
}
