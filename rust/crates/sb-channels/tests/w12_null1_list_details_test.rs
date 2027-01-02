//! A confirmation whose `details` is a list, as `ask_user` given one as its `context` asks it:
//! what each channel of the original does (`fixtures/sb-agent/W12-NULL1/ask-context.json`).

#![allow(clippy::unwrap_used)]

mod common;
mod discord_common;
mod slack;

use std::path::PathBuf;
use std::rc::Rc;

use common::telegram::{MockApi, channel as telegram};
use common::{FakeProcess, FakeTerminal, events_starting, reset_events, settled_since};
use discord_common::{allow, channel as discord, world};
use sb_channels::channels::cli::repl::CliChannel;
use sb_channels::channels::slack::app::SlackChannel;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive,
};
use sb_js::json::{self, Value};
use sb_rt::{date_now, sleep, start};

fn ok<'a>(cases: &'a [Value], name: String) -> &'a Value {
    let found = cases.iter().find(|c| {
        c.get("name")
            .and_then(Value::as_str)
            .unwrap()
            .to_string_lossy()
            == name
    });
    found.unwrap_or_else(|| panic!("{name}")).get("ok").unwrap()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

fn request(chat: &str, asked: &Value) -> ConfirmationRequest {
    ConfirmationRequest {
        chat_id: chat.to_owned(),
        user_id: None,
        question: asked.get("question").unwrap().as_str().unwrap().clone(),
        options: vec!["Continue".into(), "Cancel".into()],
        details: Some(json::parse(&text(asked.get("details").unwrap())).unwrap()),
    }
}

#[test]
fn each_channel_words_a_list_as_the_original_does() {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/ask-context.json");
    let fixture = json::parse(&sb_replay::read_to_string(file).unwrap()).unwrap();
    let cases = fixture
        .get("cases")
        .and_then(Value::as_array)
        .unwrap()
        .to_vec();
    let labels: Vec<String> = cases
        .iter()
        .filter_map(|c| {
            let name = c.get("name").and_then(Value::as_str)?.to_string_lossy();
            name.strip_suffix(": request").map(str::to_owned)
        })
        .collect();
    assert_eq!(labels.len(), 9);
    discord_common::run_test(async move {
        for label in labels {
            let asked = ok(&cases, format!("{label}: request"));

            reset_events();
            let cli = CliChannel::new(
                Rc::new(FakeTerminal::default()),
                Rc::new(FakeProcess { listener: false }),
            );
            cli.connect().await.unwrap();
            let seen = events_starting("out ").len();
            let pending = cli.clone();
            let asking = request("cli", asked);
            let answer = start(async move { pending.request_confirmation(asking).await });
            sleep(1.0).await;
            let printed = events_starting("out ");
            let wanted = ok(&cases, format!("{label}: cli")).as_array().unwrap();
            let wanted: Vec<String> = wanted
                .iter()
                .map(|w| format!("out {}", json::stringify(w).unwrap()))
                .collect();
            assert_eq!(printed[seen..], wanted[..], "{label}: cli");
            cli.disconnect().await.unwrap();
            settled_since(date_now(), answer).await.unwrap();

            let api = MockApi::new();
            let bot = telegram(&api, &[123]);
            let asking = request("42", asked);
            let sending = bot.clone();
            let _answer = start(async move { sending.request_confirmation(asking).await });
            sleep(1.0).await;
            let sent: String = api
                .of("sendMessage")
                .iter()
                .map(|p| text(p.get("text").unwrap()))
                .collect();
            let wanted = ok(&cases, format!("{label}: telegram")).as_array().unwrap();
            assert_eq!(sent, text(&wanted[0]), "{label}: telegram");

            let discord_world = world(&[("channel123", "text")]);
            let bot = discord(&discord_world, allow(&[], &[]), None);
            bot.connect().await.unwrap();
            // discord.js throws on the embed (recorded), and `requestConfirmation` answers a
            // prompt it could not send as not answered (`discord/bot.ts:618-631`).
            let wanted = ok(&cases, format!("{label}: discord"));
            assert_eq!(text(wanted.get("thrown").unwrap()), "Error", "{label}");
            let since = date_now();
            let answer = bot
                .request_confirmation(request("channel123", asked))
                .await
                .unwrap();
            assert_eq!(answer.to_string_lossy(), "timeout", "{label}: discord");
            let took = date_now() - since;
            // Not the two minutes an unanswered prompt waits; the queue has its own pace.
            assert!(took < 60_000.0, "{label}: discord {took}");
            bot.disconnect().await.unwrap();

            let gates = common::Gates::default();
            let slack_world = slack::World::new(None, gates.clone(), slack::Clock::now());
            let (deps, _) = slack::deps(&Value::Undefined, slack_world, gates);
            let bot: SlackChannel =
                SlackChannel::new(slack::config(&Value::Undefined), deps).unwrap();
            bot.connect().await.unwrap();
            let error = bot
                .request_confirmation(request("C1", asked))
                .await
                .unwrap_err();
            let wanted = ok(&cases, format!("{label}: slack"));
            assert_eq!(
                (error.name, error.message),
                (
                    text(wanted.get("thrown").unwrap()),
                    text(wanted.get("message").unwrap())
                ),
                "{label}: slack"
            );
        }
    });
}
