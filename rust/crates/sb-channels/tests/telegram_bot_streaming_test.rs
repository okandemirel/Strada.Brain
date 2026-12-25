//! `channels/telegram/bot.streaming.test.ts`.
#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::telegram::*;
use common::*;
use sb_channels::channels::telegram::channel::TelegramChannel;
use sb_contracts::channels::channel_core_interface::IChannelStreaming;
use sb_js::{JsString, len16};

const TELEGRAM_LIMIT: usize = 4096;

/// About 9000 characters.
fn long_answer() -> String {
    (0..180)
        .map(|i| format!("Line {i}: {}", "x".repeat(40)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn setup() -> (Rc<MockApi>, TelegramChannel) {
    let api = MockApi::new();
    api.respond(|method, payload| {
        let long = str_of(payload, "text").is_some_and(|t| len16(&t) > TELEGRAM_LIMIT);
        (method == "editMessageText" && long).then(|| fail(thrown("Bad Request: MESSAGE_TOO_LONG")))
    });
    let channel = channel(&api, &[1]);
    (api, channel)
}

fn without_spaces(text: &str) -> String {
    text.split_whitespace().collect()
}

#[test]
fn keeps_the_preview_within_the_limit() {
    run_virtual(async {
        let (api, channel) = setup();
        channel
            .update_streaming_message("42", "1", &JsString::from(long_answer().as_str()))
            .await
            .unwrap();
        let previews = api.texts("editMessageText");
        assert_eq!(previews.len(), 1);
        assert!(len16(&previews[0]) <= TELEGRAM_LIMIT);
    });
}

#[test]
fn puts_the_first_chunk_in_the_placeholder_and_sends_only_the_rest() {
    run_virtual(async {
        let (api, channel) = setup();
        let full = long_answer();
        channel
            .finalize_streaming_message("42", "1", &JsString::from(full.as_str()))
            .await
            .unwrap();
        let edited = api.texts("editMessageText");
        let sent = api.texts("sendMessage");
        for text in edited.iter().chain(&sent) {
            assert!(len16(text) <= TELEGRAM_LIMIT);
        }
        let shown = edited.last().unwrap();
        assert!(shown.starts_with("Line 0:"));
        assert!(!sent.iter().any(|t| t.starts_with("Line 0:")));
        let whole = std::iter::once(shown.as_str())
            .chain(sent.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(without_spaces(&whole), without_spaces(&full));
    });
}
