//! W12-NULL1, checker: a list whose texts hold lone surrogates stands joined as it is in
//! Telegram's message: the original's template is `${question}\n\n${details}`, and its joined
//! lists are recorded in `fixtures/sb-agent/W12-NULL1/checker/list-wording.ts`.

#![allow(clippy::unwrap_used)]

mod common;

use common::telegram::{MockApi, channel};
use sb_contracts::channels::channel_core_interface::{ConfirmationRequest, IChannelInteractive};
use sb_js::json::{self, Value};
use sb_rt::{sleep, start};

#[test]
fn a_joined_list_keeps_its_lone_surrogates() {
    sb_rt::run(async {
        sb_rt::use_virtual_time();
        let api = MockApi::new();
        let bot = channel(&api, &[123]);
        let asking = ConfirmationRequest {
            chat_id: "42".to_owned(),
            user_id: None,
            question: "Q".into(),
            options: vec!["Continue".into()],
            details: Some(json::parse(r#"["a\ud800",["\udc00b"]]"#).unwrap()),
        };
        let _answer = start(async move { bot.request_confirmation(asking).await });
        sleep(1.0).await;
        let sent = api.of("sendMessage");
        let text = sent[0].get("text").and_then(Value::as_str).unwrap();
        let joined: Vec<u16> = vec![0x61, 0xD800, 0x2C, 0xDC00, 0x62];
        assert!(text.units().ends_with(&joined), "{text:?}");
    })
    .unwrap();
}
