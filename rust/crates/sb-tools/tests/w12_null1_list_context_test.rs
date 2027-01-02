//! `ask_user` given a list as `context` hands the channel the list
//! (`fixtures/sb-agent/W12-NULL1/ask-context.json`, the `request` cases).

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolContext};
use sb_contracts::channels::channel_core_interface::{ConfirmationRequest, IChannelInteractive};
use sb_contracts::channels::channel_interface::Channel;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_tools::agents::tools::ask_user::AskUserTool;

#[derive(Default)]
struct Chat(RefCell<Vec<ConfirmationRequest>>);

impl Channel for Chat {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Chat {
    async fn request_confirmation(&self, r: ConfirmationRequest) -> Result<JsString, AppError> {
        self.0.borrow_mut().push(r);
        Ok("Continue".into())
    }
}

#[test]
fn the_channel_is_handed_the_list() {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/ask-context.json");
    let fixture = json::parse(&sb_replay::read_to_string(file).unwrap()).unwrap();
    let mut seen = 0;
    for case in fixture.get("cases").and_then(Value::as_array).unwrap() {
        if case.get("op").and_then(Value::as_str).unwrap() != "request" {
            continue;
        }
        let chat = Rc::new(Chat::default());
        let mut input = Object::new();
        input.insert("question", "q");
        input.insert("context", case.get("in").unwrap().clone());
        let context = ToolContext {
            chat_id: Some("1".to_owned()),
            channel: Some(chat.clone()),
            ..ToolContext::default()
        };
        sb_rt::run(async move { AskUserTool.execute(input, context).await })
            .unwrap()
            .unwrap();
        let asked = chat.0.borrow();
        let wanted = case.get("ok").unwrap();
        assert_eq!(
            Value::String(asked[0].question.clone()),
            *wanted.get("question").unwrap()
        );
        let details = json::stringify(asked[0].details.as_ref().unwrap()).unwrap();
        assert_eq!(
            Value::from(details.as_str()),
            *wanted.get("details").unwrap()
        );
        seen += 1;
    }
    assert_eq!(seen, 9);
}
