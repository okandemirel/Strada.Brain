//! A confirmation whose `details` is a list reaches the browser as the list
//! (`channels/web/channel.ts:1593-1599`).

#![allow(clippy::unwrap_used)]

mod common;

use common::web::{Setup, TestPortal, Ws};
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive,
};
use sb_js::json::Value;
use serde_json::json;

#[test]
fn the_frame_holds_the_list() {
    sb_rt::run(async {
        let portal = TestPortal::new(Setup::default());
        let ws = Ws::open(portal.port).await;
        let chat_id = ws.messages().remove(0)["chatId"]
            .as_str()
            .unwrap()
            .to_owned();
        let channel = portal.channel.clone();
        let request = ConfirmationRequest {
            chat_id,
            user_id: None,
            question: "first,second".into(),
            options: vec!["Continue".into()],
            details: Some(Value::Array(vec!["first".into(), "second".into()])),
        };
        let _asked = sb_rt::start(async move { channel.request_confirmation(request).await });
        let frame = ws.wait_type("confirmation").await;
        assert_eq!(frame["details"], json!(["first", "second"]));
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}
