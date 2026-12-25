//! `channels/telegram/bot.confirmation.test.ts`.
#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::telegram::*;
use common::*;
use sb_channels::channels::telegram::channel::TelegramChannel;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive,
};
use sb_js::json::Value;
use sb_js::{JsString, len16};
use sb_rt::{Task, start};

fn setup() -> (Rc<MockApi>, TelegramChannel) {
    let api = MockApi::new();
    let channel = channel(&api, &[123]);
    (api, channel)
}

fn ask(
    channel: &TelegramChannel,
    user: Option<&str>,
    question: &str,
    options: &[String],
) -> Task<Result<JsString, sb_contracts::AppError>> {
    let channel = channel.clone();
    let request = ConfirmationRequest {
        chat_id: "42".to_owned(),
        user_id: user.map(str::to_owned),
        question: JsString::from(question),
        options: options.iter().map(|o| JsString::from(o.as_str())).collect(),
        details: None,
    };
    start(async move { channel.request_confirmation(request).await })
}

/// `(label, callback_data)` of every button sent.
fn buttons(api: &MockApi) -> Vec<(String, String)> {
    api.of("sendMessage")
        .iter()
        .filter_map(|p| p.get("reply_markup"))
        .flat_map(|markup| list(markup, "inline_keyboard").to_vec())
        .flat_map(|row| row.as_array().unwrap().to_vec())
        .map(|b| {
            (
                str_of(&b, "text").unwrap(),
                str_of(&b, "callback_data").unwrap(),
            )
        })
        .collect()
}

fn yes_no() -> Vec<String> {
    vec!["Yes".to_owned(), "No".to_owned()]
}

#[test]
fn sends_a_sendable_payload_for_five_100_char_options_and_a_6600_char_question_then_resolves_the_clicked_option()
 {
    run_virtual(async {
        let options: Vec<String> = (0..5)
            .map(|i| {
                format!("{i} {}", "Yeniden kullan: EnemySystem ".repeat(4))
                    .chars()
                    .take(100)
                    .collect()
            })
            .collect();
        let question = "Plan step. ".repeat(600);
        let (api, channel) = setup();
        let answer = ask(&channel, Some("123"), &question, &options);
        drain().await;
        let buttons = buttons(&api);
        assert_eq!(buttons.len(), 5);

        for (_, data) in &buttons {
            let utf8: &[u8] = data.as_ref();
            assert!(utf8.len() <= 64);
        }
        for sent in api.texts("sendMessage") {
            assert!(len16(&sent) <= 4096);
        }
        // The keyboard rides on the last chunk only.
        assert!(
            api.of("sendMessage")
                .last()
                .unwrap()
                .get("reply_markup")
                .is_some()
        );

        let click = obj([(
            "callback_query",
            obj([
                ("id", text("cb")),
                ("from", obj([("id", Value::Number(123.0))])),
                ("data", text(&buttons[3].1)),
                (
                    "message",
                    obj([("chat", obj([("id", Value::Number(42.0))]))]),
                ),
            ]),
        )]);
        channel.handle_update(Rc::new(click)).await.unwrap();
        assert_eq!(answer.await.unwrap().to_string_lossy(), options[3]);
    });
}

#[test]
fn a_prompt_that_cannot_be_sent_is_not_answered_never_an_option_like_word() {
    run_virtual(async {
        let (api, channel) = setup();
        api.respond(|method, _| {
            (method == "sendMessage").then(|| fail(thrown("Bad Request: BUTTON_DATA_INVALID")))
        });
        let at = sb_rt::date_now();
        let answer = ask(&channel, None, "Confirm?", &yes_no());
        let answer = settled_since(at, answer).await;
        assert_eq!(answer.unwrap().to_string_lossy(), "timeout");
    });
}

#[test]
fn a_prompt_pending_at_disconnect_is_not_answered() {
    run_virtual(async {
        let (api, channel) = setup();
        let answer = ask(&channel, None, "Confirm?", &yes_no());
        drain().await;
        assert_eq!(api.of("sendMessage").len(), 1);
        let at = sb_rt::date_now();
        channel.disconnect().await.unwrap();
        let answer = settled_since(at, answer).await;
        assert_eq!(answer.unwrap().to_string_lossy(), "timeout");
    });
}
