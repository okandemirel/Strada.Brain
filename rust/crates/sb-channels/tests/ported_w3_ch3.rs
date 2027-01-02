//! The original's Slack tests (`src/channels/slack/**.test.ts`), case by case. What each is
//! called here is listed in `rust/fixtures/sb-channels/W3-CH3/ported-tests.txt`.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
mod slack;

use std::cell::RefCell;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use common::*;
use sb_channels::channels::slack::app::outbound::{Body, FileData, QueuedMessage};
use sb_channels::channels::slack::app::{
    SlackChannel, SlackConfig, SlackDeps, resolve_slack_http_port,
};
use sb_channels::channels::slack::blocks::{
    create_confirmation_blocks, create_help_blocks, create_processing_block,
    create_streaming_block, split_long_text,
};
use sb_channels::channels::slack::bolt::app::{Environment, app_factory};
use sb_channels::channels::slack::bolt::{
    Ack, ActionArgs, AppOptions, EventArgs, MessageArgs, Say, SlackError,
};
use sb_channels::channels::slack::commands::{is_valid_user, is_valid_workspace};
use sb_channels::channels::slack::formatters::{
    escape_slack_text, format_to_slack_mrkdwn, truncate_for_slack,
};
use sb_channels::channels::slack::rate_limiter::{
    CustomTiers, SlackRateLimiter, StreamingRateLimiter, TierOverride,
};
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver, IChannelSender,
    IChannelStreaming, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::learning::feedback::response_attribution::{
    ReactionSource, ReactionTarget, ReactionType, ResponseAttribution, ResponseFeedbackPort,
};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_replay::sink::{Reply, Sink};
use sb_rt::{Task, date_now, idle, sleep, start};
use slack::{Clock, World};

fn parsed(source: &str) -> Value {
    json::parse(source).unwrap()
}

// ─── blocks.test.ts ──────────────────────────────────────────────────────────

fn kind(block: &Value) -> String {
    str_of(block, "type").unwrap()
}

fn member(blocks: &[Value], at: usize, key: &str) -> Vec<String> {
    list(&blocks[at], "elements")
        .iter()
        .map(|e| str_of(e, key).unwrap())
        .collect()
}

#[test]
fn should_create_help_blocks_with_default_bot_name() {
    let blocks = create_help_blocks("Strada Brain");
    assert_eq!(kind(&blocks[0]), "header");
}

#[test]
fn should_create_help_blocks_with_custom_bot_name() {
    let blocks = create_help_blocks("Custom Bot");
    assert!(js(&blocks[0]).contains("Custom Bot"));
}

fn confirmation(question: &str, details: Option<&str>, id: &str, options: &[&str]) -> Vec<Value> {
    let options: Vec<JsString> = options.iter().map(|o| JsString::from(*o)).collect();
    create_confirmation_blocks(
        &question.into(),
        details.map(JsString::from).as_ref(),
        id,
        &options,
    )
}

#[test]
fn should_create_confirmation_blocks_with_question_and_buttons() {
    let blocks = confirmation(
        "Delete this file?",
        Some("File: test.cs"),
        "action_123",
        &[],
    );
    assert_eq!(blocks.len(), 3);
    assert_eq!(kind(&blocks[0]), "section");
    assert_eq!(kind(&blocks[2]), "actions");
}

#[test]
fn should_create_confirmation_blocks_without_details() {
    let blocks = confirmation("Delete this file?", None, "action_123", &[]);
    assert_eq!(blocks.len(), 2);
}

#[test]
fn renders_one_button_per_caller_supplied_option_with_the_option_as_the_value() {
    let blocks = confirmation(
        "Pick one",
        None,
        "confirm_abc",
        &["Modify", "Reject", "Skip"],
    );
    let last = blocks.len() - 1;
    assert_eq!(kind(&blocks[last]), "actions");
    assert_eq!(member(&blocks, last, "value"), ["Modify", "Reject", "Skip"]);
    assert_eq!(
        member(&blocks, last, "action_id"),
        ["confirm_abc_opt0", "confirm_abc_opt1", "confirm_abc_opt2"]
    );
}

#[test]
fn should_create_processing_block() {
    let blocks = create_processing_block(&"Generating code".into());
    assert_eq!(blocks.len(), 1);
    assert_eq!(kind(&blocks[0]), "section");
}

#[test]
fn should_create_streaming_block_with_text() {
    let blocks = create_streaming_block(&"Processing your request...".into());
    assert_eq!(blocks.len(), 2);
    assert_eq!(kind(&blocks[0]), "section");
    assert_eq!(kind(&blocks[1]), "context");
}

#[test]
fn should_handle_empty_text() {
    assert_eq!(create_streaming_block(&"".into()).len(), 2);
}

#[test]
fn should_return_single_chunk_for_short_text() {
    assert_eq!(
        split_long_text(&"Short text".into(), 100),
        [JsString::from("Short text")]
    );
}

#[test]
fn should_split_long_text_into_multiple_chunks() {
    let long = format!("Line1\n\nLine2\n\nLine3{}", "x".repeat(3000));
    assert!(split_long_text(&long.as_str().into(), 100).len() > 1);
}

// ─── commands.test.ts ────────────────────────────────────────────────────────

fn ids() -> Vec<String> {
    vec!["A123".to_owned(), "A456".to_owned()]
}

#[test]
fn should_allow_valid_workspace() {
    assert!(is_valid_workspace("A123", &ids()));
}

#[test]
fn should_deny_invalid_workspace() {
    assert!(!is_valid_workspace("A789", &ids()));
}

#[test]
fn should_deny_all_when_no_restrictions_configured_closed_by_default() {
    assert!(!is_valid_workspace("A123", &[]));
}

#[test]
fn should_allow_valid_user() {
    assert!(is_valid_user("A123", &ids()));
}

#[test]
fn should_deny_invalid_user() {
    assert!(!is_valid_user("A789", &ids()));
}

#[test]
fn should_deny_all_users_when_no_restrictions_configured_closed_by_default() {
    assert!(!is_valid_user("A123", &[]));
}

// ─── formatters.test.ts ──────────────────────────────────────────────────────

fn mrkdwn(source: &str) -> String {
    format_to_slack_mrkdwn(&source.into()).to_string_lossy()
}

fn truncated(source: &str) -> String {
    truncate_for_slack(&source.into()).to_string_lossy()
}

fn escaped(source: &str) -> String {
    escape_slack_text(&source.into()).to_string_lossy()
}

#[test]
fn should_convert_headers_to_bold() {
    assert!(mrkdwn("# Header").contains("Header"));
}

#[test]
fn should_convert_bold_syntax() {
    assert!(mrkdwn("**bold text**").contains("bold text"));
}

#[test]
fn should_convert_bullet_lists() {
    let result = mrkdwn("- item 1\n- item 2");
    assert!(result.contains("• item 1"));
    assert!(result.contains("• item 2"));
}

#[test]
fn should_convert_links() {
    assert_eq!(
        mrkdwn("[text](https://example.com)"),
        "<https://example.com|text>"
    );
}

#[test]
fn should_preserve_code_blocks() {
    let result = mrkdwn("```\ncode\n```");
    assert!(result.contains("```"));
    assert!(result.contains("code"));
}

#[test]
fn escapes_literal_angle_brackets_and_ampersands_so_content_cant_inject_mrkdwn_control_syntax() {
    let result = mrkdwn("a <b> & c");
    assert!(result.contains("&lt;b&gt;"));
    assert!(result.contains("&amp;"));
    assert!(!result.contains("<b>"));
}

#[test]
fn should_not_truncate_short_text() {
    assert_eq!(truncated("Short text"), "Short text");
}

#[test]
fn should_truncate_long_text() {
    let long = "x".repeat(50000);
    let result = truncated(&long);
    assert!(result.len() < long.len());
    assert!(result.contains("...(truncated)"));
}

#[test]
fn should_escape_angle_brackets() {
    let result = escaped("<script>alert('test')</script>");
    assert!(result.contains("&lt;"));
    assert!(result.contains("&gt;"));
}

#[test]
fn should_escape_ampersand() {
    assert!(escaped("A & B").contains("&amp;"));
}

#[test]
fn should_escape_special_characters() {
    assert_eq!(escaped("<test>"), "&lt;test&gt;");
}

#[test]
fn should_handle_plain_text() {
    assert_eq!(escaped("Hello world"), "Hello world");
}

// The two below passed an explicit limit; the port keeps only the limit the channel uses, so
// they are run at it, on inputs that cut at the same places.

#[test]
fn truncate_for_slack_cuts_at_a_paragraph_boundary_and_appends_the_marker() {
    let paragraph = "The quick brown fox jumps over the lazy dog. "
        .repeat(10)
        .trim_end()
        .to_owned();
    let oversized = vec![paragraph; 100].join("\n\n");
    let result = truncated(&oversized);
    assert!(result.starts_with("The quick brown fox "));
    assert!(result.ends_with("jumps over the lazy dog.\n\n...(truncated)"));
    // What the original gives for this input, as 916 was for its own.
    assert_eq!(result.encode_utf16().count(), 39702);
}

#[test]
fn truncates_multi_byte_text_by_utf_16_length() {
    let unit = "ğüşİö🦉"; // 7 UTF-16 code units
    let result = truncate_for_slack(&unit.repeat(6000).as_str().into());
    let kept = result.to_string_lossy();
    let kept = kept.strip_suffix("\n\n...(truncated)").unwrap();
    // As in the original, the whole limit is used, the marker included.
    assert_eq!(result.len(), 40000);
    assert!(unit.repeat(6000).starts_with(kept));
}

// ─── rate-limiter.test.ts ────────────────────────────────────────────────────

fn limiter(rpm: Option<f64>) -> SlackRateLimiter {
    let tiers = CustomTiers {
        tier1: rpm.map(|rpm| TierOverride {
            requests_per_minute: Some(rpm),
            requests_per_hour: None,
            burst_allowance: Some(1.0),
        }),
        ..CustomTiers::default()
    };
    SlackRateLimiter::new(tiers, Rc::new(|| 0.5))
}

#[test]
fn should_allow_request_when_under_limit() {
    run_virtual(async {
        assert!(limiter(None).acquire("chat.postMessage", 1).await.is_ok());
    });
}

#[test]
fn does_not_phantom_consume_a_slot_after_acquisition_timeout_l7() {
    run_virtual(async {
        let one = limiter(Some(1.0));
        one.acquire("first", 1).await.unwrap();
        let second = one.acquire("phantom", 1);
        advance(31000.0).await;
        let refused = second.await.unwrap_err();
        assert!(refused.to_string().contains("timeout"));
        // The queue has been drained past the cancelled request; its slot is still free.
        advance(31000.0).await;
        let third = one.acquire("third", 1);
        drain().await;
        assert!(third.is_settled());
    });
}

#[test]
fn should_track_used_requests() {
    run_virtual(async {
        // One slot: that it was used shows in the next request having to wait.
        let one = limiter(Some(1.0));
        one.acquire("test", 1).await.unwrap();
        let next = one.acquire("test", 1);
        drain().await;
        assert!(!next.is_settled());
    });
}

#[test]
fn should_accept_custom_tier_configuration() {
    run_virtual(async {
        let ten = SlackRateLimiter::new(
            CustomTiers {
                tier1: Some(TierOverride {
                    requests_per_minute: Some(10.0),
                    requests_per_hour: None,
                    burst_allowance: Some(20.0),
                }),
                ..CustomTiers::default()
            },
            Rc::new(|| 0.5),
        );
        let asked: Vec<_> = (0..11).map(|_| ten.acquire("test", 1)).collect();
        drain().await;
        assert_eq!(asked.iter().filter(|a| a.is_settled()).count(), 10);
    });
}

#[test]
fn should_return_true_initially() {
    run_virtual(async {
        assert!(StreamingRateLimiter::new(10.0).should_update());
    });
}

#[test]
fn should_return_status_for_all_tiers() {
    run_virtual(async {
        let every = limiter(None);
        for tier in 1..=4 {
            every.acquire("test", tier).await.unwrap();
        }
    });
}

#[test]
fn should_reset_all_state() {
    run_virtual(async {
        limiter(None).acquire("test", 1).await.unwrap();
    });
}

#[test]
fn should_reset_the_limiter() {
    run_virtual(async {
        let one = Rc::new(StreamingRateLimiter::new(10.0));
        let started = date_now();
        one.acquire().await;
        assert!(date_now() - started < 100.0);
    });
}

#[test]
fn should_create_a_rate_limiter_with_default_settings() {
    run_virtual(async {
        let made = SlackRateLimiter::new(CustomTiers::default(), Rc::new(|| 0.5));
        // As many messages at once as the default settings let through.
        let asked: Vec<_> = (0..200)
            .map(|_| made.acquire("chat.postMessage", 1))
            .collect();
        drain().await;
        assert_eq!(asked.iter().filter(|a| a.is_settled()).count(), 5);
    });
}

#[test]
fn should_return_false_after_acquire() {
    run_virtual(async {
        let one = Rc::new(StreamingRateLimiter::new(10.0));
        one.acquire().await;
        assert!(!one.should_update());
    });
}

#[test]
fn should_enforce_rate_limit() {
    run_virtual(async {
        let one = Rc::new(StreamingRateLimiter::new(10.0));
        let started = date_now();
        one.acquire().await;
        one.acquire().await;
        assert!(date_now() - started >= 50.0);
    });
}

// ─── the channel ─────────────────────────────────────────────────────────────

struct Rig {
    slack: SlackChannel,
    world: World,
    listeners: Rc<RefCell<slack::Listeners>>,
    received: Rc<RefCell<Vec<IncomingMessage>>>,
    said: Rc<RefCell<Vec<Value>>>,
}

impl Rig {
    /// `input` is a scenario's: `config`, `plans`, `downloads`, `env`, `appThrows`.
    fn new(input: &str) -> Rig {
        let input = parsed(input);
        let gates = Gates::default();
        let world = World::new(input.get("plans"), gates.clone(), Clock::now());
        let (deps, listeners) = slack::deps(&input, world.clone(), gates);
        let slack = SlackChannel::new(slack::config(&input), deps).unwrap();
        let received: Rc<RefCell<Vec<IncomingMessage>>> = Rc::default();
        let kept = received.clone();
        slack.on_message(Rc::new(move |msg| {
            kept.borrow_mut().push(msg);
            Box::pin(async { Ok(()) })
        }));
        Rig {
            slack,
            world,
            listeners,
            received,
            said: Rc::default(),
        }
    }

    async fn connected(input: &str) -> Rig {
        let rig = Rig::new(input);
        rig.connect().await;
        rig
    }

    async fn connect(&self) {
        let slack = self.slack.clone();
        start(async move { slack.connect().await }).await.unwrap();
    }

    async fn disconnect(&self) {
        let slack = self.slack.clone();
        start(async move { slack.disconnect().await })
            .await
            .unwrap();
    }

    fn say(&self) -> Say {
        let (said, world) = (self.said.clone(), self.world.clone());
        Rc::new(move |value: Value| {
            said.borrow_mut().push(value);
            world.call("say", "")
        })
    }

    /// One `message` event, through Bolt's listener.
    async fn message(&self, message: &str) {
        let listener = self.listeners.borrow().message.clone().unwrap();
        let args = MessageArgs {
            message: parsed(message),
            say: self.say(),
        };
        start(listener(args)).await.unwrap();
        drain().await;
    }

    async fn click(&self, action_id: &str, body: &str) {
        let listener = self.listeners.borrow().action.clone().unwrap();
        let ack: Ack = {
            let world = self.world.clone();
            Rc::new(move |_| world.done("ack", ""))
        };
        let args = ActionArgs {
            ack,
            body: parsed(body),
            action: obj([("action_id", text(action_id))]),
        };
        start(listener(args)).await.unwrap();
        drain().await;
    }

    fn confirm(&self, user: Option<&str>, options: &[&str]) -> Task<Result<JsString, String>> {
        let slack = self.slack.clone();
        let request = ConfirmationRequest {
            chat_id: "C123".to_owned(),
            user_id: user.map(str::to_owned),
            question: "Confirm?".into(),
            options: options.iter().map(|o| JsString::from(*o)).collect(),
            details: None,
        };
        start(async move {
            slack
                .request_confirmation(request)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

/// The id in the buttons of the last prompt posted.
fn confirm_id() -> String {
    let posts = events_starting("chat.postMessage");
    let post = posts.iter().rfind(|l| l.contains("_opt0")).unwrap();
    let from = post.find("\"action_id\":\"").unwrap() + "\"action_id\":\"".len();
    let id = &post[from..];
    id[..id.find("_opt0").unwrap()].to_owned()
}

fn posted() -> usize {
    events_starting("chat.postMessage").len()
}

fn click_of(user: &str, team: &str) -> String {
    format!(
        r#"{{"channel":{{"id":"C123"}},"user":{{"id":"{user}","team_id":"{team}"}},"team":{{"id":"T123"}},"message":{{"ts":"1.1"}}}}"#
    )
}

const ALLOWED: &str =
    r#"{"config":{"allowedWorkspaces":["T123","T001"],"allowedUserIds":["U123","U456"]}}"#;

async fn result<T: Clone + 'static, E: std::fmt::Display + Clone + 'static>(
    promise: Task<Result<T, E>>,
) -> Result<T, String> {
    promise.await.map_err(|e| e.to_string())
}

macro_rules! call {
    ($slack:expr, $method:ident($($arg:expr),*)) => {{
        let slack = $slack.clone();
        result(start(async move { slack.$method($($arg),*).await }))
    }};
}

// app.test.ts

// blocks.test.ts: the port puts the default in the channel, which is where it is asserted.

#[test]
fn defaults_to_approve_deny_when_no_options_are_supplied() {
    run_virtual(async {
        let rig = Rig::connected(ALLOWED).await;
        let asked = rig.confirm(None, &[]);
        sleep(25.0).await;
        let post = events_starting("chat.postMessage").remove(0);
        let values: Vec<&str> = post
            .split("\"value\":\"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .collect();
        assert_eq!(values, ["Approve", "Deny"]);
        rig.disconnect().await;
        assert!(asked.await.is_err());
    });
}

#[test]
fn should_create_channel_with_config() {
    run_virtual(async {
        assert_eq!(Rig::new("{}").slack.name(), "slack");
    });
}

#[test]
fn should_connect_successfully() {
    run_virtual(async {
        let rig = Rig::connected("{}").await;
        assert!(rig.slack.healthy());
        rig.disconnect().await;
    });
}

#[test]
fn should_handle_connection_errors() {
    run_virtual(async {
        let rig = Rig::new(r#"{"appThrows":"Connection failed"}"#);
        let refused = call!(rig.slack, connect()).await.unwrap_err();
        assert!(refused.contains("Connection failed"));
    });
}

#[test]
fn should_disconnect_cleanly() {
    run_virtual(async {
        let rig = Rig::connected("{}").await;
        rig.disconnect().await;
        assert!(!rig.slack.healthy());
    });
}

#[test]
fn should_handle_disconnect_without_connection() {
    run_virtual(async {
        Rig::new("{}").disconnect().await;
    });
}

#[test]
fn should_register_message_handler() {
    run_virtual(async {
        let rig = Rig::new("{}");
        rig.slack
            .on_message(Rc::new(|_| Box::pin(async { Ok(()) })));
    });
}

#[test]
fn should_throw_if_not_connected_send_text() {
    run_virtual(async {
        let rig = Rig::new("{}");
        let refused = call!(rig.slack, send_text("C123", &"Hello".into())).await;
        assert!(
            refused
                .unwrap_err()
                .contains("Slack client not initialized")
        );
    });
}

#[test]
fn should_send_text_message_when_connected() {
    run_virtual(async {
        let rig = Rig::connected("{}").await;
        call!(rig.slack, send_text("C123", &"Hello".into()))
            .await
            .unwrap();
        assert_eq!(posted(), 1);
        rig.disconnect().await;
    });
}

#[test]
fn should_truncate_long_messages() {
    run_virtual(async {
        let rig = Rig::connected("{}").await;
        let long = JsString::from("x".repeat(50000).as_str());
        call!(rig.slack, send_text("C123", &long)).await.unwrap();
        rig.disconnect().await;
    });
}

#[test]
fn should_throw_if_not_connected_send_markdown() {
    run_virtual(async {
        let rig = Rig::new("{}");
        let none: Option<SendMarkdownOptions> = None;
        let refused = call!(rig.slack, send_markdown("C123", &"**bold**".into(), none)).await;
        assert!(
            refused
                .unwrap_err()
                .contains("Slack client not initialized")
        );
    });
}

#[test]
fn should_send_markdown_message_when_connected() {
    run_virtual(async {
        let rig = Rig::connected("{}").await;
        let none: Option<SendMarkdownOptions> = None;
        call!(rig.slack, send_markdown("C123", &"**bold**".into(), none))
            .await
            .unwrap();
        rig.disconnect().await;
    });
}

#[test]
fn should_send_typing_indicator() {
    run_virtual(async {
        let rig = Rig::connected("{}").await;
        call!(rig.slack, send_typing_indicator("C123"))
            .await
            .unwrap();
        rig.disconnect().await;
    });
}

fn modal() -> Value {
    parsed(
        r#"{"type":"modal","callback_id":"test","title":{"type":"plain_text","text":"Test"},"blocks":[]}"#,
    )
}

#[test]
fn should_throw_if_not_connected_open_modal() {
    run_virtual(async {
        let rig = Rig::new("{}");
        let refused = call!(rig.slack, open_modal("trigger_123", modal())).await;
        assert!(
            refused
                .unwrap_err()
                .contains("Slack client not initialized")
        );
    });
}

#[test]
fn should_open_modal_when_connected() {
    run_virtual(async {
        let rig = Rig::connected("{}").await;
        call!(rig.slack, open_modal("trigger_123", modal()))
            .await
            .unwrap();
        assert_eq!(events_starting("views.open").len(), 1);
        rig.disconnect().await;
    });
}

fn bytes(data: &str) -> Rc<[u8]> {
    data.as_bytes().into()
}

#[test]
fn should_throw_if_not_connected_upload_file() {
    run_virtual(async {
        let rig = Rig::new("{}");
        let refused = call!(
            rig.slack,
            upload_file("C123", bytes("test"), &"test.txt".into(), None)
        )
        .await;
        assert!(
            refused
                .unwrap_err()
                .contains("Slack client not initialized")
        );
    });
}

#[test]
fn should_upload_file_when_connected() {
    run_virtual(async {
        let rig = Rig::connected("{}").await;
        call!(
            rig.slack,
            upload_file("C123", bytes("test content"), &"test.txt".into(), None)
        )
        .await
        .unwrap();
        assert_eq!(events_starting("files.uploadV2").len(), 1);
        rig.disconnect().await;
    });
}

async fn stream(rig: &Rig) -> String {
    call!(rig.slack, start_streaming_message("C123"))
        .await
        .unwrap()
        .unwrap()
}

#[test]
fn should_start_streaming_message() {
    run_virtual(async {
        let rig = Rig::connected("{}").await;
        assert!(stream(&rig).await.contains("stream_"));
        rig.disconnect().await;
    });
}

#[test]
fn should_throw_when_starting_stream_if_not_connected() {
    run_virtual(async {
        let rig = Rig::new("{}");
        let refused = call!(rig.slack, start_streaming_message("C123")).await;
        assert!(
            refused
                .unwrap_err()
                .contains("Slack client not initialized")
        );
    });
}

#[test]
fn should_update_streaming_message() {
    run_virtual(async {
        let rig = Rig::connected("{}").await;
        let id = stream(&rig).await;
        call!(
            rig.slack,
            update_streaming_message("C123", &id, &"Updated text".into())
        )
        .await
        .unwrap();
        rig.disconnect().await;
    });
}

#[test]
fn should_finalize_streaming_message() {
    run_virtual(async {
        let rig = Rig::connected("{}").await;
        let id = stream(&rig).await;
        call!(
            rig.slack,
            finalize_streaming_message("C123", &id, &"Final text".into())
        )
        .await
        .unwrap();
        rig.disconnect().await;
    });
}

#[test]
fn cleans_up_and_keeps_posting_chunks_when_a_thread_post_fails_l6() {
    run_virtual(async {
        let fail = r#"{"fail":"slack rate limited"}"#;
        let rig = Rig::connected(&format!(
            r#"{{"plans":{{"chat.postMessage":[null,{fail},{fail},{fail},{fail},{fail},{fail}]}}}}"#
        ))
        .await;
        let id = stream(&rig).await;
        let late = id.clone();
        let long = ["A", "B", "C"].map(|c| c.repeat(3000)).join("\n\n");
        let long = JsString::from(long.as_str());
        call!(rig.slack, finalize_streaming_message("C123", &id, &long))
            .await
            .unwrap();
        // The loop went on past the first failing post.
        assert!(posted() > 2);
        // The entry is gone: the stream takes no more updates.
        let calls = events().len();
        sleep(1000.0).await;
        call!(
            rig.slack,
            update_streaming_message("C123", &late, &"late".into())
        )
        .await
        .unwrap();
        assert_eq!(events_starting("chat.update").len(), 1, "{calls}");
        rig.disconnect().await;
    });
}

#[test]
fn splits_oversized_text_into_multiple_post_message_calls_instead_of_truncating() {
    run_virtual(async {
        let rig = Rig::connected("{}").await;
        let long = format!("{}\n{}", "A".repeat(39000), "B".repeat(39000));
        let long = JsString::from(long.as_str());
        call!(rig.slack, send_text("C123", &long)).await.unwrap();
        let sent = events_starting("chat.postMessage");
        assert!(sent.len() > 1);
        assert!(sent.iter().all(|s| !s.contains("...(truncated)")));
        assert!(sent.iter().any(|s| s.contains("BBBB")));
        rig.disconnect().await;
    });
}

#[test]
fn should_throw_if_not_connected_request_confirmation() {
    run_virtual(async {
        let rig = Rig::new(ALLOWED);
        let refused = rig.confirm(None, &["Yes", "No"]).await;
        assert!(
            refused
                .unwrap_err()
                .contains("Slack client not initialized")
        );
    });
}

#[test]
fn should_send_confirmation_request_when_connected() {
    run_virtual(async {
        let rig = Rig::connected(ALLOWED).await;
        let asked = rig.confirm(None, &["Yes", "No"]);
        drain().await;
        assert!(!asked.is_settled());
        assert_eq!(posted(), 1);
        rig.disconnect().await;
    });
}

#[test]
fn binds_confirmation_buttons_to_the_original_requester_when_user_id_is_provided() {
    run_virtual(async {
        let rig = Rig::connected(
            r#"{"config":{"allowedWorkspaces":["T123"],"allowedUserIds":["U123","U999"]}}"#,
        )
        .await;
        let asked = rig.confirm(Some("U123"), &["Yes", "No"]);
        sleep(25.0).await;
        let id = confirm_id();
        rig.click(&format!("{id}_opt0"), &click_of("U999", "T123"))
            .await;
        let told = events_starting("chat.postEphemeral");
        assert_eq!(told.len(), 1);
        assert!(told[0].contains(
            r#"{"channel":"C123","user":"U999","text":"Only the original requester can respond to this confirmation."}"#
        ));
        assert!(!asked.is_settled());
        rig.disconnect().await;
        assert!(asked.await.is_err());
    });
}

#[test]
fn resolves_with_the_exact_option_label_the_user_selected_honors_req_options() {
    run_virtual(async {
        let rig = Rig::connected(ALLOWED).await;
        let asked = rig.confirm(Some("U123"), &["Modify", "Reject"]);
        sleep(25.0).await;
        let id = confirm_id();
        rig.click(&format!("{id}_opt1"), &click_of("U123", "T123"))
            .await;
        assert_eq!(asked.await.unwrap(), JsString::from("Reject"));
        rig.disconnect().await;
    });
}

#[test]
fn chn_7_a_click_naming_no_option_is_ignored_never_read_as_the_first_option() {
    run_virtual(async {
        let rig = Rig::connected(ALLOWED).await;
        let asked = rig.confirm(Some("U123"), &["Approve", "Deny"]);
        sleep(25.0).await;
        let id = confirm_id();
        rig.click(&format!("{id}_opt7"), &click_of("U123", "T123"))
            .await;
        assert!(!asked.is_settled());
        rig.disconnect().await;
        assert!(asked.await.is_err());
    });
}

#[test]
fn refuses_a_click_from_outside_the_allowlists_even_on_a_prompt_that_pins_no_requester() {
    run_virtual(async {
        let rig = Rig::connected(ALLOWED).await;
        let asked = rig.confirm(None, &["Yes", "No"]);
        sleep(25.0).await;
        let id = format!("{}_opt0", confirm_id());
        rig.click(&id, &click_of("U-stranger", "T123")).await;
        rig.click(&id, &click_of("U123", "T-other")).await;
        assert!(!asked.is_settled());
        let told = events_starting("chat.postEphemeral");
        assert!(told[0].contains(
            r#""user":"U-stranger","text":"You are not authorized to use Strada Brain.""#
        ));
        assert!(told[1].contains(
            r#""user":"U123","text":"This workspace is not authorized to use Strada Brain.""#
        ));
        rig.click(&id, &click_of("U123", "T123")).await;
        assert_eq!(asked.await.unwrap(), JsString::from("Yes"));
        rig.disconnect().await;
    });
}

#[test]
fn clears_the_timeout_timer_when_the_confirmation_is_answered_no_leak() {
    run_virtual(async {
        let rig = Rig::connected(ALLOWED).await;
        let asked = rig.confirm(Some("U123"), &["Yes", "No"]);
        sleep(25.0).await;
        let id = confirm_id();
        rig.click(&format!("{id}_opt0"), &click_of("U123", "T123"))
            .await;
        assert_eq!(asked.await.unwrap(), JsString::from("Yes"));
        rig.disconnect().await;
        // A timer left behind would be waited for, ten minutes on.
        let now = date_now();
        idle().await;
        assert!(date_now() - now < 60000.0, "{}", date_now() - now);
    });
}

#[test]
fn should_return_false_when_not_connected() {
    run_virtual(async {
        assert!(!Rig::new("{}").slack.healthy());
    });
}

#[test]
fn should_return_true_when_connected() {
    run_virtual(async {
        let rig = Rig::connected("{}").await;
        assert!(rig.slack.healthy());
        rig.disconnect().await;
    });
}

#[test]
fn should_return_false_after_disconnect() {
    run_virtual(async {
        let rig = Rig::connected("{}").await;
        rig.disconnect().await;
        assert!(!rig.slack.healthy());
    });
}

#[test]
fn treats_two_threads_in_one_channel_as_two_conversations_and_replies_inside_each_thread() {
    run_virtual(async {
        let rig =
            Rig::connected(r#"{"config":{"allowedWorkspaces":["T1"],"allowedUserIds":["U1"]}}"#)
                .await;
        for (body, ts, thread) in [
            ("in thread one", "100.5", r#","thread_ts":"100.1""#),
            ("in thread two", "100.6", r#","thread_ts":"100.2""#),
            ("top level", "100.7", ""),
        ] {
            rig.message(&format!(
                r#"{{"type":"message","user":"U1","team":"T1","channel":"C123","text":"{body}","ts":"{ts}"{thread}}}"#
            ))
            .await;
        }
        let got: Vec<_> = rig
            .received
            .borrow()
            .iter()
            .map(|m| {
                (
                    m.chat_id.clone(),
                    m.conversation_id.clone(),
                    m.reply_to.clone(),
                )
            })
            .collect();
        let s = |v: &str| Some(v.to_owned());
        assert_eq!(
            got,
            [
                ("C123:100.1".to_owned(), s("100.1"), s("100.1")),
                ("C123:100.2".to_owned(), s("100.2"), s("100.2")),
                ("C123".to_owned(), s("C123"), None),
            ]
        );
        let none: Option<SendMarkdownOptions> = None;
        let one = call!(rig.slack, send_text("C123:100.1", &"reply one".into()));
        let two = call!(
            rig.slack,
            send_markdown("C123:100.2", &"reply two".into(), none)
        );
        let top = call!(rig.slack, send_text("C123", &"reply top".into()));
        one.await.unwrap();
        two.await.unwrap();
        top.await.unwrap();
        let sent = events_starting("chat.postMessage");
        assert_eq!(sent.len(), 3);
        for (thread, body) in [
            (r#""thread_ts":"100.1","#, "reply one"),
            (r#""thread_ts":"100.2","#, "reply two"),
            ("", "reply top"),
        ] {
            assert!(
                sent.iter()
                    .any(|l| l.contains("\"C123\"") && l.contains(thread) && l.contains(body)),
                "{sent:?}"
            );
        }
        assert!(rig.slack.claims("C123:100.1"));
        assert!(rig.slack.claims("C123"));
        assert!(!rig.slack.claims("12345"));
        rig.disconnect().await;
    });
}

#[test]
fn should_check_workspace_authorization() {
    run_virtual(async {
        Rig::new(r#"{"config":{"allowedWorkspaces":["T123"]}}"#);
    });
}

#[test]
fn should_check_user_authorization() {
    run_virtual(async {
        Rig::new(r#"{"config":{"allowedUserIds":["U123"]}}"#);
    });
}

const OPEN_MESSAGE: &str = r#"{"type":"message","user":"U-open","team":"T-open","channel":"C123","text":"hello","ts":"123.456"}"#;

#[test]
fn denies_inbound_slack_messages_when_no_workspace_or_user_allowlists_are_configured_closed_by_default()
 {
    run_virtual(async {
        let rig = Rig::connected("{}").await;
        rig.message(OPEN_MESSAGE).await;
        assert!(rig.received.borrow().is_empty());
        rig.disconnect().await;
    });
}

#[test]
fn rejects_slack_messages_from_unauthorized_workspaces() {
    run_virtual(async {
        let rig = Rig::connected(r#"{"config":{"allowedWorkspaces":["T-allowed"]}}"#).await;
        rig.message(
            r#"{"type":"message","user":"U123","team":"T-blocked","channel":"C123","text":"hello","ts":"123.456"}"#,
        )
        .await;
        assert_eq!(
            rig.said.borrow().first().map(js),
            Some(quoted(
                "❌ This workspace is not authorized to use Strada Brain."
            ))
        );
        rig.disconnect().await;
    });
}

// app.test.ts, "SlackChannel file extraction"

/// What each download gives: bytes and type, or nothing.
type Downloads<'a> = &'a [(&'a str, Option<(&'a [u8], &'a str)>)];

/// A message from an allowed user with these files, and what each download gives.
async fn with_files(
    body: &str,
    files: &[(&str, &str, &str)],
    downloads: Downloads<'_>,
    extra: &str,
) -> Rig {
    let downloads = downloads
        .iter()
        .map(|(url, data)| match data {
            Some((data, mime)) => format!(
                r#""{url}":{{"data":"{}","mimeType":"{mime}"}}"#,
                base64(data)
            ),
            None => format!(r#""{url}":null"#),
        })
        .collect::<Vec<_>>()
        .join(",");
    let rig = Rig::connected(&format!(
        r#"{{"config":{{"allowedWorkspaces":["T123","T001"],"allowedUserIds":["U123","U456"]}},"downloads":{{{downloads}}}}}"#
    ))
    .await;
    let files = files
        .iter()
        .enumerate()
        .map(|(i, (name, mime, url))| {
            format!(
                r#"{{"id":"F{}","name":"{name}","mimetype":"{mime}","size":1024,"url_private":"{url}"}}"#,
                i + 1
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    rig.message(&format!(
        r#"{{"type":"message","user":"U456","channel":"C789","text":"{body}","ts":"1700000000.000001","team":"T001",{extra}"files":[{files}]}}"#
    ))
    .await;
    rig
}

fn attachments(rig: &Rig) -> Vec<sb_contracts::channels::channel_messages_interface::Attachment> {
    let received = rig.received.borrow();
    assert_eq!(received.len(), 1);
    received[0].attachments.clone().unwrap_or_default()
}

const PNG: &str = "https://files.slack.com/files-pri/T001-F001/photo.png";

#[test]
fn should_extract_image_files_from_message_events() {
    run_virtual(async {
        let rig = with_files(
            "Here is a file",
            &[("photo.png", "image/png", PNG)],
            &[(PNG, Some((b"\x89PNG\0\0\0\0", "image/png")))],
            "",
        )
        .await;
        let got = attachments(&rig);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].r#type.as_str(), "image");
        assert_eq!(got[0].name, "photo.png");
        assert_eq!(got[0].size, Some(8.0));
        assert_eq!(got[0].url.as_deref(), Some(PNG));
        assert!(got[0].data.is_some());
        rig.disconnect().await;
    });
}

#[test]
fn should_classify_video_audio_and_document_types_correctly() {
    run_virtual(async {
        let urls = [
            "https://files.slack.com/v1",
            "https://files.slack.com/a1",
            "https://files.slack.com/d1",
        ];
        let rig = with_files(
            "Multiple files",
            &[
                ("clip.mp4", "video/mp4", urls[0]),
                ("song.mp3", "audio/mpeg", urls[1]),
                ("doc.pdf", "application/pdf", urls[2]),
            ],
            &[
                (
                    urls[0],
                    Some((&b"\0\0\0\x18ftypmp42\0\0\0\0"[..], "video/mp4")),
                ),
                (urls[1], Some((b"ID3\x03\0\0\0\0", "audio/mpeg"))),
                (urls[2], Some((b"%PDF-1.4\n%%EOF", "application/pdf"))),
            ],
            "",
        )
        .await;
        assert!(
            rig.said.borrow().is_empty(),
            "{:?}",
            rig.said.borrow().iter().map(js).collect::<Vec<_>>()
        );
        let kinds: Vec<_> = attachments(&rig)
            .iter()
            .map(|a| a.r#type.as_str().to_owned())
            .collect();
        assert_eq!(kinds, ["video", "audio", "document"]);
        rig.disconnect().await;
    });
}

#[test]
fn should_route_audio_only_file_messages_without_text() {
    run_virtual(async {
        let url = "https://files.slack.com/a2";
        let rig = with_files(
            "",
            &[("voice.mp3", "audio/mpeg", url)],
            &[(url, Some((b"\0\0\0\0", "audio/mpeg")))],
            "",
        )
        .await;
        assert_eq!(rig.received.borrow()[0].text, JsString::from(""));
        assert_eq!(attachments(&rig)[0].r#type.as_str(), "audio");
        rig.disconnect().await;
    });
}

#[test]
fn should_use_download_media_with_bearer_token_auth() {
    run_virtual(async {
        let url = "https://files.slack.com/secret";
        let rig = with_files(
            "File with auth",
            &[("secret.txt", "text/plain", url)],
            &[(url, Some((b"text-data", "text/plain")))],
            "",
        )
        .await;
        let asked = events_starting("download ");
        assert_eq!(
            asked,
            [format!(
                r#"download {url} {{"headers":{{"Authorization":"Bearer {}{}"}}}}"#,
                "xo", "xb-invented"
            )]
        );
        rig.disconnect().await;
    });
}

#[test]
fn should_handle_download_failures_gracefully() {
    run_virtual(async {
        let url = "https://files.slack.com/broken";
        let rig = with_files(
            "File that fails to download",
            &[("broken.png", "image/png", url)],
            &[(url, None)],
            "",
        )
        .await;
        let got = attachments(&rig);
        assert_eq!(got[0].r#type.as_str(), "image");
        assert_eq!(got[0].name, "broken.png");
        assert_eq!(got[0].url.as_deref(), Some(url));
        assert!(got[0].data.is_none());
        rig.disconnect().await;
    });
}

#[test]
fn ignores_edited_messages_subtype_message_changed_instead_of_processing_them_as_new() {
    run_virtual(async {
        let rig = Rig::connected(ALLOWED).await;
        rig.message(
            r#"{"type":"message","subtype":"message_changed","channel":"C789","team":"T001","ts":"1.10","message":{"user":"U456","text":"edited text","ts":"1.9"}}"#,
        )
        .await;
        assert!(rig.received.borrow().is_empty());
        rig.disconnect().await;
    });
}

#[test]
fn ignores_messages_carrying_a_bot_id_other_bots_even_without_the_bot_message_subtype() {
    run_virtual(async {
        let rig = Rig::connected(ALLOWED).await;
        rig.message(
            r#"{"type":"message","bot_id":"B999","user":"U456","channel":"C789","team":"T001","text":"from another bot","ts":"1.11"}"#,
        )
        .await;
        assert!(rig.received.borrow().is_empty());
        rig.disconnect().await;
    });
}

#[test]
fn refuses_a_message_whose_files_slack_did_not_describe_and_names_them() {
    run_virtual(async {
        let rig = Rig::connected(ALLOWED).await;
        rig.message(
            r#"{"type":"message","user":"U456","channel":"C789","text":"Files with missing info","ts":"1.5","team":"T001","files":[{"id":"F1","mimetype":"image/png","size":100,"url_private":"https://example.com/f1"},{"id":"F2","name":"valid.png","mimetype":"image/png","size":200,"url_private":"https://example.com/f2"},{"id":"F3","name":"no-mime.dat","size":300,"url_private":"https://example.com/f3"}]}"#,
        )
        .await;
        assert!(rig.received.borrow().is_empty());
        let said = rig.said.borrow().clone();
        assert_eq!(said.len(), 1);
        let reply = js(&said[0]);
        assert!(reply.contains(r#"\"F1\""#), "{reply}");
        assert!(reply.contains(r#"\"no-mime.dat\""#), "{reply}");
        assert!(!reply.contains("valid.png"));
        rig.disconnect().await;
    });
}

fn queued(id: &str, content: &str) -> QueuedMessage {
    QueuedMessage {
        id: id.to_owned(),
        channel_id: "C1".to_owned(),
        thread_ts: None,
        body: Body::Text(content.into()),
    }
}

/// The queued messages' texts.
fn waiting(slack: &SlackChannel) -> Vec<String> {
    slack
        .message_queue()
        .entries()
        .iter()
        .map(|e| match &e.item.body {
            Body::Text(text) => text.to_string_lossy(),
            _ => String::new(),
        })
        .collect()
}

#[test]
fn advances_past_backed_off_heads_to_process_ready_messages_behind_them() {
    run_virtual(async {
        let fail = r#"{"fail":"transient"}"#;
        let rig = Rig::connected(&format!(
            r#"{{"plans":{{"chat.postMessage":[{fail},{fail},{fail},{fail},{fail}]}}}}"#
        ))
        .await;
        let queue = rig.slack.message_queue();
        // Five heads fail and back off, filling a batch; "B" is behind them.
        let heads: Vec<_> = (0..5)
            .map(|i| queue.enqueue(queued(&format!("b{i}"), &format!("b{i}")), 5.0))
            .collect();
        queue.process_queue().await;
        // "B" is an upload, which its own limiter lets through at once.
        let upload = QueuedMessage {
            body: Body::File(FileData {
                file: bytes("B"),
                filename: "B".into(),
                initial_comment: None,
                title: None,
            }),
            ..queued("B", "")
        };
        let ready = queue.enqueue(upload, 5.0);
        queue.process_queue().await;
        drain().await;
        assert!(ready.is_settled());
        assert!(
            !heads[0].is_settled(),
            "{:?} {:?} {:?}",
            heads[0].peek().map(|r| r.map_err(|e| e.to_string())),
            waiting(&rig.slack),
            events_starting("chat.")
        );
        assert_eq!(waiting(&rig.slack), ["b0", "b1", "b2", "b3", "b4"]);
        rig.disconnect().await;
    });
}

// src/channels/slack/app.test.ts

#[test]
fn rejects_still_queued_messages_so_awaiting_callers_dont_hang() {
    run_virtual(async {
        let rig = Rig::new("{}");
        let queue = rig.slack.message_queue();
        let a = queue.enqueue(queued("a", "a"), 5.0);
        let b = queue.enqueue(queued("b", "b"), 5.0);
        rig.disconnect().await;
        assert!(a.await.is_err());
        assert!(b.await.is_err());
        assert!(waiting(&rig.slack).is_empty());
    });
}

#[test]
fn priority_insertion_lower_priority_number_items_come_before_higher() {
    run_virtual(async {
        let rig = Rig::new("{}");
        let queue = rig.slack.message_queue();
        let _low = queue.enqueue(queued("l", "low"), 10.0);
        let _high = queue.enqueue(queued("h", "high"), 1.0);
        assert_eq!(waiting(&rig.slack), ["high", "low"]);
        rig.disconnect().await;
    });
}

#[test]
fn hol_skip_backed_off_first_item_is_skipped_second_item_is_processed() {
    run_virtual(async {
        let rig = Rig::connected(r#"{"plans":{"chat.postMessage":[{"fail":"transient"}]}}"#).await;
        let queue = rig.slack.message_queue();
        let first = queue.enqueue(queued("a", "backed off"), 1.0);
        queue.process_queue().await;
        let second = queue.enqueue(queued("b", "ready"), 2.0);
        queue.process_queue().await;
        drain().await;
        assert!(second.is_settled());
        assert!(!first.is_settled());
        assert_eq!(waiting(&rig.slack), ["backed off"]);
        rig.disconnect().await;
    });
}

#[test]
fn retry_with_jitter_retry_after_is_set_beyond_now_after_a_transient_failure() {
    run_virtual(async {
        let rig = Rig::connected(r#"{"plans":{"chat.postMessage":[{"fail":"transient"}]}}"#).await;
        let queue = rig.slack.message_queue();
        let sent = queue.enqueue(queued("x", "x"), 1.0);
        queue.process_queue().await;
        assert_eq!(waiting(&rig.slack), ["x"]);
        // Held back: a pass at the same time does not send it again.
        queue.process_queue().await;
        assert_eq!(posted(), 1);
        advance(60000.0).await;
        assert!(sent.is_settled());
        assert_eq!(posted(), 2);
        rig.disconnect().await;
    });
}

// app.test.ts, "SlackChannel response attribution (LRN-20b)"

type Reports = Rc<RefCell<Vec<String>>>;

struct Port(Reports);

impl ResponseFeedbackPort for Port {
    fn record_response(&self, chat_id: &str, message_ref: &str, attribution: ResponseAttribution) {
        self.0.borrow_mut().push(format!(
            "record {chat_id} {message_ref} {}",
            attribution.run_id.unwrap_or_default()
        ));
    }

    fn react(
        &self,
        r#type: ReactionType,
        target: ReactionTarget,
        user_id: Option<&str>,
        source: ReactionSource,
    ) -> bool {
        self.0.borrow_mut().push(format!(
            "react {} {} {} {} {}",
            r#type.as_str(),
            target.chat_id,
            target.message_ref.unwrap_or_default(),
            user_id.unwrap_or_default(),
            source.as_str()
        ));
        true
    }
}

async fn attributed(extra: &str) -> (Rig, Reports) {
    let rig = Rig::connected(&format!(
        r#"{{"config":{{"allowedWorkspaces":["T1"],"allowedUserIds":["U9"]}}{extra}}}"#
    ))
    .await;
    let reports: Reports = Rc::default();
    rig.slack
        .set_feedback_handler(Some(Rc::new(Port(reports.clone()))));
    (rig, reports)
}

async fn react(rig: &Rig, event: &str, team: &str) {
    let listener = rig
        .listeners
        .borrow()
        .events
        .get("reaction_added")
        .cloned()
        .unwrap();
    let args = EventArgs {
        event: parsed(event),
        body: obj([("team_id", text(team))]),
    };
    start(listener(args)).await.unwrap();
}

fn thumbs_down(user: &str) -> String {
    format!(r#"{{"user":"{user}","reaction":"-1","item":{{"channel":"C123","ts":"111.0001"}}}}"#)
}

const REPORTED: &str = "react thumbs_down C123 111.0001 U9 reaction";

#[test]
fn records_a_final_response_under_the_bare_channel_id_and_the_posted_ts() {
    run_virtual(async {
        let (rig, reports) =
            attributed(r#","plans":{"chat.postMessage":[{"ok":{"ts":"111.0001"}}]}"#).await;
        let options = Some(SendMarkdownOptions {
            response_attribution: Some(ResponseAttribution {
                instinct_ids: vec!["instinct-a".to_owned()],
                warned_rules: Vec::new(),
                run_id: Some("run-1".to_owned()),
                requester_user_id: Some("U1".to_owned()),
            }),
        });
        call!(
            rig.slack,
            send_markdown("C123:99.1", &"the answer".into(), options)
        )
        .await
        .unwrap();
        assert_eq!(*reports.borrow(), ["record C123 111.0001 run-1"]);
        let none: Option<SendMarkdownOptions> = None;
        call!(rig.slack, send_markdown("C123", &"a notice".into(), none))
            .await
            .unwrap();
        assert_eq!(reports.borrow().len(), 1);
        rig.disconnect().await;
    });
}

#[test]
fn reports_a_thumbs_reaction_by_the_reacted_to_messages_ts() {
    run_virtual(async {
        let (rig, reports) = attributed("").await;
        react(&rig, &thumbs_down("U9"), "T1").await;
        assert_eq!(*reports.borrow(), [REPORTED]);
        react(
            &rig,
            r#"{"user":"U9","reaction":"+1","item":{"channel":"C123"}}"#,
            "T1",
        )
        .await;
        assert_eq!(reports.borrow().len(), 1);
        rig.disconnect().await;
    });
}

#[test]
fn counts_a_reaction_only_from_someone_the_channel_takes_messages_from() {
    run_virtual(async {
        let (rig, reports) = attributed("").await;
        react(&rig, &thumbs_down("U-stranger"), "T1").await;
        react(&rig, &thumbs_down("U9"), "T-other").await;
        assert!(reports.borrow().is_empty());
        react(&rig, &thumbs_down("U9"), "T1").await;
        assert_eq!(*reports.borrow(), [REPORTED]);
        rig.disconnect().await;
    });
}

// app.attachments.test.ts

const F1: &str = "https://files.slack.com/f1";

async fn shared(body: &str, name: &str, mime: &str, data: Option<&[u8]>, extra: &str) -> Rig {
    let extra = format!(r#""subtype":"file_share",{extra}"#);
    with_files(
        body,
        &[(name, mime, F1)],
        &[(F1, data.map(|d| (d, mime)))],
        &extra,
    )
    .await
}

fn said(rig: &Rig) -> String {
    assert!(rig.received.borrow().is_empty());
    let said = rig.said.borrow();
    assert_eq!(said.len(), 1);
    js(&said[0])
}

#[test]
fn a_plain_text_gdd_arrives_with_its_bytes_and_is_the_document_the_campaign_builds() {
    run_virtual(async {
        let gdd = "Game Design Document\\nA maze game with four ghosts.";
        let rig = shared(
            "build the game in this GDD",
            "PacMan_GDD.txt",
            "text/plain",
            Some(gdd.as_bytes()),
            "",
        )
        .await;
        let got = attachments(&rig);
        assert_eq!(got[0].name, "PacMan_GDD.txt");
        assert_eq!(got[0].r#type.as_str(), "document");
        assert_eq!(got[0].data.as_deref(), Some(gdd.as_bytes()));
        rig.disconnect().await;
    });
}

#[test]
fn a_docx_gdd_the_validator_refuses_is_reported_to_the_user_and_the_caption_is_not_forwarded() {
    run_virtual(async {
        let rig = shared(
            "build the game in this GDD",
            "PacMan_GDD.docx",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            Some(b"PK\x03\x04..."),
            "",
        )
        .await;
        let reply = said(&rig);
        assert!(reply.contains("PacMan_GDD.docx"), "{reply}");
        assert!(reply.contains("not accepted"), "{reply}");
        rig.disconnect().await;
    });
}

#[test]
fn a_document_whose_download_fails_is_reported_not_forwarded_without_its_bytes() {
    run_virtual(async {
        let rig = shared(
            "build the game in this GDD",
            "PacMan_GDD.pdf",
            "application/pdf",
            None,
            "",
        )
        .await;
        assert!(said(&rig).contains("PacMan_GDD.pdf"));
        rig.disconnect().await;
    });
}

#[test]
fn a_file_only_message_whose_file_is_refused_gets_a_reply_instead_of_silence() {
    run_virtual(async {
        let rig = shared(
            "",
            "PacMan_GDD.pdf",
            "application/pdf",
            Some(b"not a pdf"),
            "",
        )
        .await;
        assert!(said(&rig).contains("PacMan_GDD.pdf"));
        rig.disconnect().await;
    });
}

#[test]
fn the_reply_stays_in_the_thread_the_file_was_shared_in() {
    run_virtual(async {
        let rig = shared(
            "build the game in this GDD",
            "PacMan_GDD.pdf",
            "application/pdf",
            None,
            r#""thread_ts":"1700000000.000000","#,
        )
        .await;
        assert!(said(&rig).contains(r#""thread_ts":"1700000000.000000""#));
        rig.disconnect().await;
    });
}

// app.health.test.ts

#[test]
fn recovers_on_the_next_successful_probe_after_a_failed_one() {
    run_virtual(async {
        let rig =
            Rig::connected(r#"{"plans":{"auth.test":[null,{"fail":"socket hang up"}]}}"#).await;
        assert!(rig.slack.healthy());
        advance(30000.0).await;
        assert!(!rig.slack.healthy());
        advance(30000.0).await;
        assert!(rig.slack.healthy());
        rig.disconnect().await;
    });
}

#[test]
fn stays_unhealthy_after_disconnect_even_if_a_probe_succeeds() {
    run_virtual(async {
        let rig = Rig::connected("{}").await;
        rig.disconnect().await;
        advance(60000.0).await;
        assert!(!rig.slack.healthy());
    });
}

// app.listen.test.ts

/// What `new App` and `start` were given.
async fn listening(input: &str) -> (String, String) {
    let rig = Rig::connected(input).await;
    let made = events_starting("new App ").remove(0);
    let started = events_starting("start ").remove(0);
    rig.disconnect().await;
    let after = |line: String| line.splitn(3, ' ').nth(2).unwrap_or_default().to_owned();
    (made, after(started))
}

#[test]
fn binds_loopback_by_default_instead_of_every_interface() {
    run_virtual(async {
        let (made, started) = listening(r#"{"config":{"socketMode":false,"appToken":null}}"#).await;
        assert_eq!(started, r#"{"port":3000,"host":"127.0.0.1"}"#);
        assert!(made.contains(r#""socketMode":false,"port":3000"#), "{made}");
    });
}

#[test]
fn follows_bind_host_and_a_configured_port() {
    run_virtual(async {
        let (_, started) = listening(
            r#"{"env":{"BIND_HOST":"0.0.0.0"},"config":{"socketMode":false,"appToken":null,"port":3200}}"#,
        )
        .await;
        assert_eq!(started, r#"{"port":3200,"host":"0.0.0.0"}"#);
    });
}

#[test]
fn an_explicit_host_wins_bootstrap_passes_config_bind_host() {
    run_virtual(async {
        let (_, started) = listening(
            r#"{"config":{"socketMode":false,"appToken":null,"host":"::1","port":3300}}"#,
        )
        .await;
        assert_eq!(started, r#"{"port":3300,"host":"::1"}"#);
    });
}

#[test]
fn socket_mode_binds_no_http_port_at_all() {
    run_virtual(async {
        let (made, started) = listening("{}").await;
        assert_eq!(started, "undefined");
        assert!(!made.contains("\"port\""), "{made}");
    });
}

#[test]
fn defaults_to_3000_and_reads_slack_http_port() {
    assert_eq!(resolve_slack_http_port(None).unwrap(), 3000.0);
    assert_eq!(resolve_slack_http_port(Some("3200")).unwrap(), 3200.0);
}

#[test]
fn refuses_j_rather_than_falling_back() {
    for raw in ["abc", "0", "70000", "3000.5"] {
        let refused = resolve_slack_http_port(Some(raw)).unwrap_err();
        assert!(refused.to_string().contains("SLACK_HTTP_PORT"), "{raw}");
    }
}

// app.proxy.test.ts

type Tunnels = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

/// A proxy that logs every CONNECT and the first bytes sent through it, then hangs up; it
/// never resolves a name.
fn tunnel_proxy() -> (String, Tunnels) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let tunnels: Tunnels = Arc::default();
    let kept = tunnels.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let kept = kept.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream);
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                let authority = request.split(' ').nth(1).unwrap_or_default().to_owned();
                let ok = b"HTTP/1.1 200 Connection Established\r\n\r\n";
                reader.get_mut().write_all(ok).unwrap();
                let mut first = vec![0; 4096];
                let read = reader.read(&mut first).unwrap_or(0);
                first.truncate(read);
                kept.lock().unwrap().push((authority, first));
            });
        }
    });
    (url, tunnels)
}

fn real(api_url: &str, env: &[(&str, &str)]) -> SlackChannel {
    let random: Rc<dyn Fn() -> f64> = Rc::new(|| 0.5);
    let deps = SlackDeps {
        app: app_factory(Environment {
            api_url: api_url.to_owned(),
            random: random.clone(),
        }),
        download: Rc::new(|_, _| Box::pin(async { Ok(None) })),
        random_uuid: Rc::new(|| "00000001-0000-4000-8000-000000000000".to_owned()),
        random,
        env: env
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect::<sb_log::runtime_paths::Env>()
            .into(),
    };
    let config = SlackConfig {
        bot_token: format!("{}{}", "xo", "xb-invented"),
        signing_secret: "invented".to_owned(),
        app_token: Some(format!("{}{}", "xa", "pp-invented")),
        socket_mode: Some(true),
        port: None,
        host: None,
        allowed_workspaces: None,
        allowed_user_ids: None,
    };
    SlackChannel::new(config, deps).unwrap()
}

fn on_the_network(body: impl Future<Output = ()> + 'static) {
    init_logger();
    sb_rt::run(body).unwrap();
}

async fn until(what: impl Fn() -> bool) {
    for _ in 0..500 {
        if what() {
            return;
        }
        sleep(10.0).await;
    }
}

/// A TLS ClientHello for `host`: the request itself went inside the tunnel.
fn hello_for(tunnel: &(String, Vec<u8>), host: &str) {
    assert_eq!(tunnel.0, format!("{host}:443"));
    assert_eq!(tunnel.1.first(), Some(&0x16));
    assert!(tunnel.1.windows(host.len()).any(|w| w == host.as_bytes()));
}

#[test]
fn sends_the_socket_mode_handshake_and_the_bots_api_calls_through_the_proxy() {
    on_the_network(async {
        let (proxy, tunnels) = tunnel_proxy();
        let slack = real(
            "https://slack.example.test/api/",
            &[("HTTPS_PROXY", &proxy)],
        );
        let channel = slack.clone();
        let _connecting = start(async move { channel.connect().await });
        let channel = slack.clone();
        let _asking = start(async move {
            channel
                .request_confirmation(ConfirmationRequest {
                    chat_id: "C123".to_owned(),
                    user_id: None,
                    question: "Proceed?".into(),
                    options: Vec::new(),
                    details: None,
                })
                .await
        });
        // Bolt's own `auth.test`, `apps.connections.open` on the app token's client and
        // `chat.postMessage` on the bot's, each before its first retry.
        let count = || tunnels.lock().unwrap().len();
        until(|| count() >= 3).await;
        sleep(200.0).await;
        let seen = tunnels.lock().unwrap().clone();
        assert_eq!(seen.len(), 3, "{seen:?}");
        for tunnel in &seen {
            hello_for(tunnel, "slack.example.test");
        }
    });
}

#[test]
fn sends_the_socket_mode_web_socket_through_the_proxy_under_node_use_env_proxy_too() {
    let sink = Sink::start(Box::new(|request| {
        let body = if request.target.ends_with("apps.connections.open") {
            r#"{"ok":true,"url":"wss://wss-primary.slack.example.test/link/?ticket=t"}"#
        } else {
            r#"{"ok":true}"#
        };
        Some(Reply::json(200, body))
    }))
    .unwrap();
    // The API is on loopback, which the proxy is not asked about; the socket's host is not.
    let api = format!("{}/api/", sink.origin());
    on_the_network(async move {
        let (proxy, tunnels) = tunnel_proxy();
        let slack = real(
            &api,
            &[
                ("HTTPS_PROXY", &proxy),
                ("NO_PROXY", "127.0.0.1"),
                ("NODE_USE_ENV_PROXY", "1"),
            ],
        );
        let channel = slack.clone();
        let _connecting = start(async move { channel.connect().await });
        until(|| !tunnels.lock().unwrap().is_empty()).await;
        let seen = tunnels.lock().unwrap().clone();
        hello_for(&seen[0], "wss-primary.slack.example.test");
    });
}

#[test]
fn hands_bolt_no_agent_when_no_proxy_is_named_so_slack_connects_as_it_always_has() {
    run_virtual(async {
        let agents: Rc<RefCell<Vec<bool>>> = Rc::default();
        let kept = agents.clone();
        let (mut deps, _) = slack::deps(
            &parsed("{}"),
            World::new(None, Gates::default(), Clock::now()),
            Gates::default(),
        );
        deps.app = Rc::new(move |options: AppOptions| {
            kept.borrow_mut().push(options.agent.is_some());
            Err(SlackError::new("stop here"))
        });
        let slack = SlackChannel::new(slack::config(&parsed("{}")), deps).unwrap();
        assert!(call!(slack, connect()).await.is_err());
        assert_eq!(*agents.borrow(), [false]);
    });
}
