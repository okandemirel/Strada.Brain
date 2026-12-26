//! `channels/discord/bot.confirmation.test.ts` (CHN-7).

#![allow(clippy::unwrap_used)]

mod common;
mod discord_common;

use std::rc::Rc;

use discord_common::*;
use sb_channels::channels::discord::bot::DiscordChannel;
use sb_channels::channels::discord::bot::client::InteractionKind;
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_rt::{Task, start};

fn long_options() -> Vec<JsString> {
    (0..5)
        .map(|i| {
            let text = format!("{i} {}", "Reuse the existing EnemySystem ".repeat(4));
            JsString::from(text.as_str()).substring(0, Some(100))
        })
        .collect()
}

fn setup() -> (Rc<World>, DiscordChannel) {
    let world = world(&[("c1", "text")]);
    let bot = channel(&world, allow(&["u1"], &[]), None);
    (world, bot)
}

fn request(user: Option<&str>, question: &str, options: Vec<JsString>) -> ConfirmationRequest {
    ConfirmationRequest {
        chat_id: "c1".to_owned(),
        user_id: user.map(str::to_owned),
        question: question.into(),
        options,
        details: None,
    }
}

fn yes_no() -> Vec<JsString> {
    vec!["Yes".into(), "No".into()]
}

fn asked(bot: &DiscordChannel, request: ConfirmationRequest) -> Task<Result<JsString, AppError>> {
    let bot = bot.clone();
    start(async move { bot.request_confirmation(request).await })
}

fn units_of(value: &Value) -> usize {
    value.as_str().unwrap().len()
}

#[test]
fn builds_a_sendable_prompt_for_five_100_char_options_and_a_6600_char_plan() {
    run_test(async {
        let (_world, bot) = setup();
        let mut prompt = request(None, &"Plan step. ".repeat(600), long_options());
        prompt.details = Some("d".repeat(3000).as_str().into());
        let answer = asked(&bot, prompt);
        pass(150.0).await;

        let sent = calls_of("send");
        let payload = sb_js::json::parse(sent[0].strip_prefix("send c1 ").unwrap()).unwrap();
        let embed = &payload.get("embeds").unwrap().as_array().unwrap()[0];
        assert!(units_of(embed.get("description").unwrap()) <= 4096);
        let field = &embed.get("fields").unwrap().as_array().unwrap()[0];
        assert!(units_of(field.get("value").unwrap()) <= 1024);
        let buttons: Vec<&Value> = payload
            .get("components")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|row| row.get("components").unwrap().as_array().unwrap())
            .collect();
        assert_eq!(buttons.len(), 5);
        for button in buttons {
            assert!(units_of(button.get("custom_id").unwrap()) <= 100);
            assert!(units_of(button.get("label").unwrap()) <= 80);
        }
        bot.disconnect().await.unwrap();
        answer.await.unwrap();
    });
}

#[test]
fn resolves_the_option_the_clicked_buttons_index_names() {
    run_test(async {
        let (world, bot) = setup();
        let answer = asked(&bot, request(Some("u1"), "Pick", long_options()));
        pass(150.0).await;
        let ids = bot.pending_confirmation_ids();
        assert_eq!(ids.len(), 1);
        let click = InteractionKind::Button {
            custom_id: format!("{}:3", ids[0]),
        };
        interact(&world, "c1", "u1", None, click);
        turns().await;
        assert_eq!(answer.await.unwrap(), long_options()[3]);
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn a_prompt_that_could_not_be_sent_settles_as_not_answered_not_as_cancelled() {
    run_test(async {
        let (world, bot) = setup();
        bot.connect().await.unwrap();
        // The queue tries three times.
        for _ in 0..3 {
            world.plan("send:c1", Step::Fail(AppError::new("Invalid Form Body")));
        }
        let answer = asked(&bot, request(None, "Confirm?", yes_no()));
        assert_eq!(answer.await.unwrap().to_string_lossy(), "timeout");
        assert_eq!(calls_of("send").len(), 3);
        assert!(bot.pending_confirmation_ids().is_empty());
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn a_prompt_pending_at_disconnect_settles_as_not_answered() {
    run_test(async {
        let (_world, bot) = setup();
        let answer = asked(&bot, request(None, "Confirm?", yes_no()));
        pass(150.0).await;
        assert_eq!(bot.pending_confirmation_ids().len(), 1);
        bot.disconnect().await.unwrap();
        assert_eq!(answer.await.unwrap().to_string_lossy(), "timeout");
    });
}
