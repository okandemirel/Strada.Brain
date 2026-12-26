//! `channels/discord/bot.slash-reply.test.ts` (CHN-6).

#![allow(clippy::unwrap_used)]

mod common;
mod discord_common;

use std::cell::Cell;
use std::rc::Rc;

use discord_common::*;
use sb_channels::channels::discord::bot::DiscordChannel;
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{IChannelCore, IChannelSender};
use sb_js::JsString;

#[derive(Clone, Copy)]
enum Handler {
    Returns,
    Answers,
    Throws,
}

fn setup(handler: Handler) -> (Rc<World>, DiscordChannel, Rc<Cell<u32>>) {
    let world = world(&[("channel-1", "text")]);
    let bot = channel(&world, allow(&["user-1"], &[]), None);
    let handled = Rc::new(Cell::new(0));
    let (within, count) = (bot.clone(), handled.clone());
    bot.on_message(Rc::new(move |message| {
        count.set(count.get() + 1);
        let bot = within.clone();
        Box::pin(async move {
            match handler {
                Handler::Returns => Ok(()),
                Handler::Answers => {
                    let answer = JsString::from("Direct answer");
                    bot.send_text(&message.chat_id, &answer).await
                }
                Handler::Throws => Err(AppError::new("boom")),
            }
        })
    }));
    (world, bot, handled)
}

async fn command(world: &Rc<World>) {
    let question = ask("What does EnemySystem do?");
    interact(world, "channel-1", "user-1", None, question);
    pass(150.0).await;
}

#[test]
fn answers_when_the_handler_returns_before_any_reply_was_sent() {
    run_test(async {
        // The daemon's router buffers the task and returns at once.
        let (world, bot, handled) = setup(Handler::Returns);
        command(&world).await;
        assert_eq!(handled.get(), 1);
        assert_eq!(calls_of("idefer").len(), 1);
        let edits = calls_of("iedit");
        assert_eq!(edits.len(), 1);
        assert!(edits[0].contains("reply is posted in this channel"));

        // The real answer arrives later as a channel message, not into the interaction.
        let answer = JsString::from("EnemySystem spawns enemies.");
        bot.send_text("channel-1", &answer).await.unwrap();
        assert_eq!(calls_of("iedit").len(), 1);
        assert_eq!(
            calls_of("send"),
            [r#"send channel-1 "EnemySystem spawns enemies.""#]
        );
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn a_reply_produced_while_the_command_is_handled_still_goes_into_the_interaction_once() {
    run_test(async {
        let (world, bot, _) = setup(Handler::Answers);
        command(&world).await;
        assert_eq!(calls_of("iedit"), [r#"iedit i1 "Direct answer""#]);
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn answers_with_an_error_message_when_the_handler_throws() {
    run_test(async {
        let (world, bot, _) = setup(Handler::Throws);
        command(&world).await;
        // `handleSlashCommand` rejects, which the listener catches and logs.
        let caught = logged("Error handling interaction");
        assert!(caught.iter().any(|m| m.contains("boom")), "{caught:?}");
        assert_eq!(calls_of("iedit").len(), 1);
        bot.disconnect().await.unwrap();
    });
}
