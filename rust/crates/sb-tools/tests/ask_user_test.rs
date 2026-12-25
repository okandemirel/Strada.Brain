//! `src/agents/tools/ask-user.test.ts`

#![allow(clippy::unwrap_used)]

mod common;
mod misc_support;

use std::cell::RefCell;
use std::rc::Rc;

use common::{array, text};
use misc_support::{Reply, call, context, project};
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolContext};
use sb_contracts::channels::channel_core_interface::{ConfirmationRequest, IChannelInteractive};
use sb_contracts::channels::channel_interface::Channel;
use sb_js::JsString;
use sb_js::json::Value;
use sb_tools::agents::tools::ask_user::AskUserTool;

struct Chat {
    answer: &'static str,
    asked: RefCell<Vec<ConfirmationRequest>>,
}

impl Channel for Chat {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Chat {
    async fn request_confirmation(&self, r: ConfirmationRequest) -> Result<JsString, AppError> {
        self.asked.borrow_mut().push(r);
        Ok(JsString::from(self.answer))
    }
}

/// A channel that sends and cannot ask.
struct Mute;

impl Channel for Mute {}

fn chat(answer: &'static str) -> Rc<Chat> {
    Rc::new(Chat {
        answer,
        asked: RefCell::default(),
    })
}

fn ask(
    input: Vec<(&'static str, Value)>,
    channel: Option<Rc<dyn Channel>>,
    chat_id: Option<&str>,
) -> Reply {
    let (_dir, root) = project();
    let context = ToolContext {
        chat_id: chat_id.map(str::to_owned),
        channel,
        ..context(&root)
    };
    sb_rt::run(async move { call(&AskUserTool, input, context).await }).unwrap()
}

fn options(list: &[&str]) -> Value {
    array(list.iter().map(text).collect())
}

fn strings(list: &[JsString]) -> Vec<String> {
    list.iter().map(JsString::to_string_lossy).collect()
}

const OTHER: &str = "Other (I'll type my answer)";

#[test]
fn has_correct_name_and_schema() {
    assert_eq!(AskUserTool.name(), "ask_user");
    let schema = Value::Object(AskUserTool.input_schema());
    assert!(common::items(&schema, "required").contains(&text("question")));
}

#[test]
fn returns_user_response_from_confirmation() {
    let channel = chat("Turn-based");
    let result = ask(
        vec![
            ("question", text("What type?")),
            ("options", options(&["Turn-based", "Real-time"])),
            ("recommended", text("Turn-based")),
        ],
        Some(channel.clone()),
        Some("test-chat"),
    );

    assert_eq!(result.content, "User answered: Turn-based");
    assert_eq!(result.is_error, None);
    let asked = channel.asked.borrow();
    assert_eq!(asked.len(), 1);
    let offered = strings(&asked[0].options);
    assert!(offered.contains(&"Turn-based".to_owned()));
    assert!(offered.contains(&"Real-time".to_owned()));
    assert!(!offered.contains(&OTHER.to_owned()));
}

#[test]
fn handles_timeout() {
    let result = ask(
        vec![("question", text("Hello?"))],
        Some(chat("timeout")),
        Some("test-chat"),
    );
    assert!(result.content.contains("did not respond"));
}

#[test]
fn handles_open_ended_question_no_options() {
    let result = ask(
        vec![("question", text("Should I proceed?"))],
        Some(chat("Yes")),
        Some("test-chat"),
    );
    assert_eq!(result.content, "User answered: Yes");
}

#[test]
fn returns_error_when_question_is_empty() {
    let result = ask(vec![], None, None);
    assert!(result.failed());
    assert!(result.content.contains("Error"));
}

#[test]
fn returns_error_when_question_is_whitespace_only() {
    let result = ask(vec![("question", text("   "))], None, None);
    assert!(result.failed());
    assert!(result.content.contains("Error"));
}

#[test]
fn includes_recommended_option_in_message() {
    let channel = chat("Option A");
    ask(
        vec![
            ("question", text("Pick?")),
            ("options", options(&["Option A", "Option B"])),
            ("recommended", text("Option A")),
        ],
        Some(channel.clone()),
        Some("c"),
    );
    let question = channel.asked.borrow()[0].question.to_string_lossy();
    assert!(question.contains("recommended"));
}

#[test]
fn includes_context_in_the_question_message() {
    let channel = chat("Yes");
    ask(
        vec![
            ("question", text("Continue?")),
            ("context", text("The project has unsaved changes.")),
        ],
        Some(channel.clone()),
        Some("c"),
    );
    let question = channel.asked.borrow()[0].question.to_string_lossy();
    assert!(question.contains("unsaved changes"));
}

#[test]
fn does_not_include_other_option_user_selects_from_provided_options() {
    let channel = chat("A");
    ask(
        vec![
            ("question", text("Pick?")),
            ("options", options(&["A", "B"])),
        ],
        Some(channel.clone()),
        Some("c"),
    );
    let offered = strings(&channel.asked.borrow()[0].options);
    assert_eq!(offered, ["A", "B"]);
    assert!(!offered.contains(&OTHER.to_owned()));
}

#[test]
fn falls_back_gracefully_when_channel_has_no_interactivity() {
    let result = ask(vec![("question", text("Pick?"))], None, Some("c"));
    assert!(result.content.contains("Unable to ask user interactively"));
}

#[test]
fn falls_back_when_channel_exists_but_lacks_request_confirmation() {
    let result = ask(
        vec![("question", text("Pick?"))],
        Some(Rc::new(Mute)),
        Some("c"),
    );
    assert!(result.content.contains("Unable to ask user interactively"));
}

#[test]
fn uses_continue_cancel_default_options_for_open_ended_questions() {
    let channel = chat("Continue");
    ask(
        vec![("question", text("Continue?"))],
        Some(channel.clone()),
        Some("c"),
    );
    let offered = strings(&channel.asked.borrow()[0].options);
    assert_eq!(offered, ["Continue", "Cancel"]);
}
