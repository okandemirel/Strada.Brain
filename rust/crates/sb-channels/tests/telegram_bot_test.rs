//! `channels/telegram/bot.test.ts`. grammY's handlers are reached through `handle_update`, with
//! the Bot API mocked. The validators of `media-processor` are the real ones, led by what is
//! downloaded and declared instead of being mocked.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::telegram::*;
use common::*;
use sb_channels::channels::hub::hub_channel::HubMember;
use sb_channels::channels::telegram::channel::{TELEGRAM_MENU_COMMANDS, TelegramChannel};
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver, IChannelSender,
    SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::channels::channel_messages_interface::{
    AttachmentType, ChannelType, IncomingMessage,
};
use sb_js::{JsString, len16};
use sb_rt::{Task, start};

const PARSE_MARKDOWN: &str = "Markdown";

type Received = Rc<RefCell<Vec<IncomingMessage>>>;

fn setup() -> (Rc<MockApi>, TelegramChannel) {
    let api = MockApi::new();
    let channel = channel(&api, &[123, 456]);
    (api, channel)
}

fn handler(channel: &TelegramChannel) -> Received {
    let received = Received::default();
    let kept = received.clone();
    channel.on_message(Rc::new(move |msg| {
        kept.borrow_mut().push(msg);
        Box::pin(async { Ok(()) })
    }));
    received
}

/// Hands one update over and waits for the chat's routing.
async fn deliver(channel: &TelegramChannel, source: &str) {
    channel.handle_update(update(source)).await.unwrap();
    drain().await;
}

/// A message from user 123 in chat 42 with these members.
async fn message(channel: &TelegramChannel, members: &str) {
    let source = format!(
        r#"{{"message":{{"chat":{{"id":42}},"from":{{"id":123}},"date":1700000000,{members}}}}}"#
    );
    deliver(channel, &source).await;
}

fn command_members(line: &str) -> String {
    let length = len16(line.split(' ').next().unwrap());
    format!(
        r#""text":{},"entities":[{{"type":"bot_command","offset":0,"length":{length}}}]"#,
        quoted(line)
    )
}

fn js_text(value: &str) -> JsString {
    JsString::from(value)
}

async fn send_text(channel: &TelegramChannel, value: &str) {
    channel.send_text("42", &js_text(value)).await.unwrap();
}

async fn send_markdown(
    channel: &TelegramChannel,
    value: &str,
    options: Option<SendMarkdownOptions>,
) {
    channel
        .send_markdown("42", &js_text(value), options)
        .await
        .unwrap();
}

#[test]
fn has_correct_name() {
    assert_eq!(setup().1.name(), "telegram");
}

#[test]
fn registers_auth_middleware() {
    run_virtual(async {
        let (api, channel) = setup();
        let received = handler(&channel);
        // What the middleware does is all that shows it: a stranger's update goes no further.
        deliver(
            &channel,
            r#"{"message":{"chat":{"id":42},"from":{"id":999},"text":"hi","date":1}}"#,
        )
        .await;
        assert!(received.borrow().is_empty());
        assert_eq!(api.of("sendMessage").len(), 1);
    });
}

#[test]
fn auth_middleware_blocks_unauthorized_user() {
    run_virtual(async {
        let (api, channel) = setup();
        let received = handler(&channel);
        deliver(
            &channel,
            r#"{"message":{"chat":{"id":42},"from":{"id":999},"text":"hi","date":1}}"#,
        )
        .await;
        assert!(api.texts("sendMessage")[0].contains("not authorized"));
        assert!(received.borrow().is_empty());
    });
}

#[test]
fn auth_middleware_allows_authorized_user() {
    run_virtual(async {
        let (api, channel) = setup();
        let received = handler(&channel);
        message(&channel, r#""text":"hi""#).await;
        assert_eq!(received.borrow().len(), 1);
        assert!(api.of("sendMessage").is_empty());
    });
}

#[test]
fn send_text_calls_bot_api() {
    run_virtual(async {
        let (api, channel) = setup();
        send_text(&channel, "Hello").await;
        assert_eq!(
            api.bodies("sendMessage"),
            [r#"{"chat_id":42,"text":"Hello"}"#]
        );
    });
}

#[test]
fn send_markdown_with_fallback_on_error() {
    run_virtual(async {
        let (api, channel) = setup();
        let first = std::cell::Cell::new(true);
        api.respond(move |method, _| {
            (method == "sendMessage" && first.replace(false)).then(|| fail(thrown("parse error")))
        });
        send_markdown(&channel, "**bold**", None).await;
        assert_eq!(
            api.bodies("sendMessage"),
            [
                r#"{"chat_id":42,"text":"**bold**","parse_mode":"Markdown"}"#,
                r#"{"chat_id":42,"text":"**bold**"}"#,
            ]
        );
    });
}

#[test]
fn send_typing_indicator_sends_typing_action() {
    run_virtual(async {
        let (api, channel) = setup();
        channel.typing_indicator("42").unwrap().await.unwrap();
        assert_eq!(
            api.bodies("sendChatAction"),
            [r#"{"chat_id":42,"action":"typing"}"#]
        );
    });
}

#[test]
fn chunks_messages_over_4096_chars_so_no_body_is_ever_oversized() {
    run_virtual(async {
        let (api, channel) = setup();
        api.respond(|method, payload| {
            let long = str_of(payload, "text").is_some_and(|t| len16(&t) > 4096);
            (method == "sendMessage" && long)
                .then(|| fail(thrown("Bad Request: message is too long")))
        });
        let long = "x".repeat(10_000);
        send_markdown(&channel, &long, None).await;
        let sent = api.texts("sendMessage");
        assert!(sent.len() >= 3);
        assert!(sent.iter().all(|t| len16(t) <= 4096));
        assert_eq!(sent.concat(), long);
    });
}

#[test]
fn keeps_the_plain_text_fallback_within_the_4096_limit() {
    run_virtual(async {
        let (api, channel) = setup();
        api.respond(|method, payload| {
            (method == "sendMessage" && payload.get("parse_mode").is_some())
                .then(|| fail(thrown("can't parse entities")))
        });
        send_markdown(&channel, &"y".repeat(10_000), None).await;
        let plain: Vec<_> = api
            .of("sendMessage")
            .into_iter()
            .filter(|p| p.get("parse_mode").is_none())
            .collect();
        assert!(plain.len() >= 3);
        for call in &plain {
            assert!(len16(&str_of(call, "text").unwrap()) <= 4096);
        }
    });
}

#[test]
fn retries_a_throttled_chunk_honoring_retry_after_instead_of_aborting_the_message() {
    run_virtual(async {
        let (api, channel) = setup();
        let first = std::cell::Cell::new(true);
        api.respond(move |method, _| {
            (method == "sendMessage" && first.replace(false)).then(|| {
                fail(refused(
                    "sendMessage",
                    429.0,
                    "Too Many Requests",
                    Some(2.0),
                ))
            })
        });
        let sending = channel.clone();
        let sent = start(async move { sending.send_text("42", &js_text("hello")).await });
        advance(2100.0).await;
        assert_eq!(api.of("sendMessage").len(), 2);
        settled_since(sb_rt::date_now(), sent).await.unwrap();
        let bodies = api.bodies("sendMessage");
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[1], r#"{"chat_id":42,"text":"hello"}"#);
    });
}

#[test]
fn propagates_non_429_errors_without_retrying() {
    run_virtual(async {
        let (api, channel) = setup();
        api.respond(|method, _| {
            (method == "sendMessage")
                .then(|| fail(refused("sendMessage", 403.0, "Forbidden", None)))
        });
        let error = channel
            .send_text("42", &js_text("hello"))
            .await
            .unwrap_err();
        assert_eq!(error.name, "GrammyError");
        assert_eq!(api.of("sendMessage").len(), 1);
    });
}

#[test]
fn serializes_concurrent_sends_to_the_same_chat_in_order() {
    run_virtual(async {
        let (api, channel) = setup();
        let order: Rc<RefCell<Vec<String>>> = Rc::default();
        let gate: Rc<RefCell<Option<Task<()>>>> = Rc::default();
        let (seen, held) = (order.clone(), gate.clone());
        api.respond(move |method, payload| {
            if method != "sendMessage" {
                return None;
            }
            let value = str_of(payload, "text").unwrap();
            seen.borrow_mut().push(format!("start:{value}"));
            let wait = held.borrow().is_none().then(Task::<()>::pending);
            if let Some(wait) = &wait {
                held.replace(Some(wait.clone()));
            }
            let seen = seen.clone();
            Some(Box::pin(async move {
                if let Some(wait) = wait {
                    wait.await;
                }
                seen.borrow_mut().push(format!("end:{value}"));
                Ok(obj([]))
            }) as Answer)
        });

        let send = |value: &'static str| {
            let channel = channel.clone();
            start(async move { channel.send_text("42", &js_text(value)).await })
        };
        let (a, b) = (send("A"), send("B"));
        drain().await;
        assert_eq!(*order.borrow(), ["start:A"]);
        gate.borrow().clone().unwrap().settle(());
        a.await.unwrap();
        b.await.unwrap();
        assert_eq!(*order.borrow(), ["start:A", "end:A", "start:B", "end:B"]);
    });
}

#[test]
fn on_message_stores_handler() {
    let (_, channel) = setup();
    handler(&channel);
}

#[test]
fn routes_message_text_to_handler() {
    run_virtual(async {
        let (_, channel) = setup();
        let received = handler(&channel);
        message(&channel, r#""text":"hello""#).await;
        let got = received.borrow()[0].clone();
        assert_eq!(got.channel_type, ChannelType::Telegram);
        assert_eq!(got.chat_id, "42");
        assert_eq!(got.user_id, "123");
        assert_eq!(got.text.to_string_lossy(), "hello");
    });
}

#[test]
fn callback_query_auth_check_blocks_unauthorized_user() {
    run_virtual(async {
        let (api, channel) = setup();
        channel
            .handle_callback_query(update(
                r#"{"callback_query":{"id":"cb","from":{"id":999},"data":"confirm_test:Yes"}}"#,
            ))
            .await;
        assert_eq!(api.texts("answerCallbackQuery"), ["Unauthorized"]);
    });
}

#[test]
fn only_allows_the_original_requester_to_answer_a_confirmation() {
    run_virtual(async {
        let (api, channel) = setup();
        let asking = channel.clone();
        let answer = start(async move {
            asking
                .request_confirmation(ConfirmationRequest {
                    chat_id: "42".to_owned(),
                    user_id: Some("123".to_owned()),
                    question: js_text("Confirm?"),
                    options: vec![js_text("Yes"), js_text("No")],
                    details: None,
                })
                .await
        });
        drain().await;
        deliver(
            &channel,
            r#"{"callback_query":{"id":"cb","from":{"id":456},"data":"confirm_testuuid1234:0","message":{"chat":{"id":42}}}}"#,
        )
        .await;
        assert_eq!(
            api.texts("answerCallbackQuery"),
            ["Only the original requester can respond."]
        );
        // Still pending: disconnect settles only what nobody answered.
        let at = sb_rt::date_now();
        channel.disconnect().await.unwrap();
        let answer = settled_since(at, answer).await;
        assert_eq!(answer.unwrap().to_string_lossy(), "timeout");
    });
}

#[test]
fn is_healthy_reflects_polling_liveness_not_just_init_state() {
    run_virtual(async {
        let (_, channel) = setup();
        assert!(!channel.is_healthy());
        channel.connect().await.unwrap();
        assert!(channel.is_healthy());
    });
}

/// How many times polling was started: each start deletes the webhook first.
fn starts(api: &MockApi) -> usize {
    api.of("deleteWebhook").len()
}

fn conflict_once(api: &MockApi) {
    let first = std::cell::Cell::new(true);
    api.respond(move |method, _| {
        (method == "getUpdates" && first.replace(false)).then(|| {
            fail(refused(
                "getUpdates",
                409.0,
                "Conflict: terminated by other getUpdates request",
                None,
            ))
        })
    });
}

#[test]
fn restarts_long_polling_after_a_fatal_409_conflict() {
    run_virtual(async {
        let (api, channel) = setup();
        conflict_once(&api);
        channel.connect().await.unwrap();
        advance(0.0).await;
        assert!(!channel.is_healthy());
        advance(30_000.0).await;
        assert_eq!(starts(&api), 2);
        assert_eq!(
            api.bodies("deleteWebhook")[1],
            r#"{"drop_pending_updates":false}"#
        );
        assert!(channel.is_healthy());
    });
}

#[test]
fn does_not_retry_auth_class_fatal_errors() {
    run_virtual(async {
        let (api, channel) = setup();
        api.respond(|method, _| {
            (method == "deleteWebhook")
                .then(|| fail(refused("deleteWebhook", 401.0, "Unauthorized", None)))
        });
        channel.connect().await.unwrap();
        advance(600_000.0).await;
        assert_eq!(starts(&api), 1);
        assert!(!channel.is_healthy());
    });
}

#[test]
fn disconnect_cancels_a_scheduled_polling_retry() {
    run_virtual(async {
        let (api, channel) = setup();
        api.respond(|method, payload| {
            (method == "getUpdates" && payload.get("limit").is_none())
                .then(|| fail(refused("getUpdates", 409.0, "Conflict", None)))
        });
        channel.connect().await.unwrap();
        advance(0.0).await;
        channel.disconnect().await.unwrap();
        advance(600_000.0).await;
        assert_eq!(starts(&api), 1);
        assert!(!channel.is_healthy());
    });
}

/// A channel whose downloads are `found`, and whose `getFile` names `path`.
fn media_channel(
    path: &'static str,
    found: Option<(&'static [u8], &'static str)>,
) -> (Rc<MockApi>, TelegramChannel) {
    let api = MockApi::new();
    api.respond(move |method, payload| {
        (method == "getFile").then(|| {
            let id = str_of(payload, "file_id").unwrap();
            answer(obj([("file_id", text(&id)), ("file_path", text(path))]))
        })
    });
    let channel = channel_with(api.clone(), &[123, 456], move |_| {
        found.map(|(data, mime)| media(data, mime))
    });
    (api, channel)
}

const JPEG: Option<(&[u8], &str)> = Some((&[0xff, 0xd8, 0xff], "image/jpeg"));

#[test]
fn registers_media_handlers() {
    run_virtual(async {
        let kinds: [(&str, &[u8], &str, AttachmentType); 5] = [
            (
                r#""photo":[{"file_id":"f"}]"#,
                &[0xff, 0xd8, 0xff],
                "image/jpeg",
                AttachmentType::Image,
            ),
            (
                r#""document":{"file_id":"f","mime_type":"application/pdf"}"#,
                b"%PDF",
                "application/pdf",
                AttachmentType::Document,
            ),
            (
                r#""video":{"file_id":"f","mime_type":"video/mp4"}"#,
                b"mp4",
                "video/mp4",
                AttachmentType::Video,
            ),
            (
                r#""voice":{"file_id":"f"}"#,
                b"ogg",
                "audio/ogg",
                AttachmentType::Audio,
            ),
            (
                r#""audio":{"file_id":"f"}"#,
                b"mp3",
                "audio/mpeg",
                AttachmentType::Audio,
            ),
        ];
        for (members, data, mime, kind) in kinds {
            let api = MockApi::new();
            let channel = channel_with(api.clone(), &[123], move |_| Some(media(data, mime)));
            let received = handler(&channel);
            message(&channel, members).await;
            let got = received.borrow();
            assert_eq!(got.len(), 1, "{members}");
            assert_eq!(got[0].attachments.as_ref().unwrap()[0].r#type, kind);
        }
    });
}

#[test]
fn routes_photo_message_with_attachment_to_handler() {
    run_virtual(async {
        let (api, channel) = media_channel("photos/photo.jpg", JPEG);
        let received = handler(&channel);
        message(
            &channel,
            r#""photo":[{"file_id":"small","width":90,"height":90},{"file_id":"large","width":800,"height":600}],"caption":"check this image""#,
        )
        .await;
        assert_eq!(api.bodies("getFile"), [r#"{"file_id":"large"}"#]);
        let got = received.borrow()[0].clone();
        assert_eq!(got.channel_type, ChannelType::Telegram);
        assert_eq!(got.chat_id, "42");
        assert_eq!(got.user_id, "123");
        assert_eq!(got.text.to_string_lossy(), "check this image");
        assert!(got.attachments.unwrap().iter().any(|a| {
            a.r#type == AttachmentType::Image
                && a.name == "photo.jpg"
                && a.mime_type.as_deref() == Some("image/jpeg")
        }));
    });
}

#[test]
fn routes_document_message_with_attachment_to_handler() {
    run_virtual(async {
        let (_, channel) = media_channel("documents/report.pdf", JPEG);
        let received = handler(&channel);
        message(
            &channel,
            r#""document":{"file_id":"doc-1","file_name":"report.pdf","mime_type":"application/pdf"},"caption":"here is the report""#,
        )
        .await;
        let got = received.borrow()[0].clone();
        assert_eq!(got.channel_type, ChannelType::Telegram);
        assert_eq!(got.chat_id, "42");
        assert_eq!(got.text.to_string_lossy(), "here is the report");
        assert!(got.attachments.unwrap().iter().any(|a| {
            a.r#type == AttachmentType::Document
                && a.name == "report.pdf"
                && a.mime_type.as_deref() == Some("application/pdf")
        }));
    });
}

#[test]
fn replies_not_ready_when_no_handler_is_set() {
    run_virtual(async {
        let (api, channel) = media_channel("photos/p.jpg", JPEG);
        message(
            &channel,
            r#""photo":[{"file_id":"f1","width":100,"height":100}]"#,
        )
        .await;
        assert_eq!(
            api.texts("sendMessage"),
            ["Brain is not ready yet. Please try again later."]
        );
    });
}

/// Delivers a refused file and returns the one reply; the handler must not have been called.
async fn refusal(channel: &TelegramChannel, api: &MockApi, members: &str) -> String {
    let received = handler(channel);
    message(channel, members).await;
    assert!(received.borrow().is_empty());
    let replies = api.texts("sendMessage");
    assert_eq!(replies.len(), 1);
    replies[0].clone()
}

#[test]
fn tells_the_user_when_a_download_fails_and_does_not_forward_the_caption_as_if_no_file_was_sent_audited_2026_09_02()
 {
    run_virtual(async {
        let (api, channel) = media_channel("photos/p.jpg", None);
        let reply = refusal(
            &channel,
            &api,
            r#""photo":[{"file_id":"f1","width":100,"height":100}],"caption":"broken image""#,
        )
        .await;
        assert!(reply.contains("p.jpg"));
        let low = reply.to_lowercase();
        assert!(low.contains("download"));
        assert!(
            [
                "not sent",
                "not forwarded",
                "not been sent",
                "not been forwarded"
            ]
            .iter()
            .any(|p| low.contains(p)),
            "{reply}"
        );
    });
}

#[test]
fn tells_the_user_when_a_document_fails_validation_naming_the_reason_and_does_not_build_from_the_caption_alone_audited_2026_09_02()
 {
    run_virtual(async {
        let (api, channel) = media_channel("documents/WidgetShop_GDD.docx", JPEG);
        let reply = refusal(
            &channel,
            &api,
            r#""document":{"file_id":"doc-1","file_name":"WidgetShop_GDD.docx","mime_type":"application/vnd.openxmlformats-officedocument.wordprocessingml.document"},"caption":"build this game""#,
        )
        .await;
        assert!(reply.contains("WidgetShop_GDD.docx"));
        assert!(reply.contains("Unsupported media type"), "{reply}");
    });
}

#[test]
fn tells_the_user_when_a_photo_fails_the_magic_byte_check_instead_of_routing_a_blank_message_audited_2026_09_02()
 {
    run_virtual(async {
        let (api, channel) = media_channel("photos/p.jpg", Some((b"not a picture", "image/jpeg")));
        let reply = refusal(
            &channel,
            &api,
            r#""photo":[{"file_id":"f1","width":100,"height":100}]"#,
        )
        .await;
        assert!(
            reply.to_lowercase().contains("content does not match"),
            "{reply}"
        );
    });
}

fn with_feedback() -> (Rc<MockApi>, TelegramChannel, Rc<KeptFeedback>) {
    let api = MockApi::new();
    let channel = channel(&api, &[123]);
    let port = Rc::new(KeptFeedback::default());
    channel.set_feedback_handler(Some(port.clone()));
    (api, channel, port)
}

#[test]
fn records_each_sent_chunks_message_id_and_plain_sends_not_at_all() {
    run_virtual(async {
        let (api, channel, port) = with_feedback();
        let next = std::cell::Cell::new(501.0);
        api.respond(move |method, _| {
            (method == "sendMessage").then(|| {
                let id = next.replace(next.get() + 1.0);
                answer(obj([("message_id", sb_js::json::Value::Number(id))]))
            })
        });
        let attribution = attribution_of("run-1", "123");
        let long = format!("{}\n\n{}", "a".repeat(4000), "b".repeat(1000));
        send_markdown(
            &channel,
            &long,
            Some(SendMarkdownOptions {
                response_attribution: Some(attribution.clone()),
            }),
        )
        .await;
        assert_eq!(
            *port.recorded.borrow(),
            [
                ("42".to_owned(), "501".to_owned(), attribution.clone()),
                ("42".to_owned(), "502".to_owned(), attribution),
            ]
        );
        send_markdown(&channel, "a notice", None).await;
        assert_eq!(port.recorded.borrow().len(), 2);
    });
}

#[test]
fn feedback_as_a_reply_names_the_replied_to_message_on_its_own_it_names_none() {
    run_virtual(async {
        let (_, channel, port) = with_feedback();
        let members = format!(
            r#"{},"reply_to_message":{{"message_id":501}}"#,
            command_members("/feedback down")
        );
        message(&channel, &members).await;
        assert_eq!(
            port.reactions.borrow().last().unwrap(),
            &(
                "thumbs_down",
                "42".to_owned(),
                Some("501".to_owned()),
                "123".to_owned(),
                "button"
            )
        );
        message(&channel, &command_members("/feedback up")).await;
        assert_eq!(
            port.reactions.borrow().last().unwrap(),
            &(
                "thumbs_up",
                "42".to_owned(),
                None,
                "123".to_owned(),
                "button"
            )
        );
    });
}

#[test]
fn says_there_is_nothing_to_judge_when_the_reaction_reached_no_recorded_response() {
    run_virtual(async {
        let (api, channel, port) = with_feedback();
        port.refuse.set(true);
        message(&channel, &command_members("/feedback up")).await;
        assert_eq!(
            api.texts("sendMessage"),
            ["No recent response to give feedback on."]
        );
    });
}

/// Stand-in for `detectCommand` of `src/tasks/command-detector.ts`, a later wave's: the slash
/// commands of its `PREFIX_COMMANDS`.
fn detect_command(line: &str) -> bool {
    const PREFIX: [&str; 46] = [
        "status",
        "cancel",
        "tasks",
        "detail",
        "help",
        "pause",
        "resume",
        "model",
        "iptal",
        "durum",
        "gorevler",
        "detay",
        "yardim",
        "duraklat",
        "devam",
        "goal",
        "hedef",
        "autonomous",
        "autonomy",
        "otonom",
        "otonomi",
        "persona",
        "kisilik",
        "daemon",
        "agent",
        "ajan",
        "routing",
        "yonlendirme",
        "token",
        "budget",
        "butce",
        "retry",
        "dene",
        "continue",
        "surdur",
        "vault",
        "campaign",
        "kampanya",
        "build",
        "insa",
        "measure",
        "olc",
        "guardian",
        "bekci",
        "run",
        "calistir",
    ];
    line.strip_prefix('/').is_some_and(|c| PREFIX.contains(&c))
}

#[test]
fn advertises_only_commands_the_daemon_handles() {
    let bot_native = ["start", "help", "feedback"];
    for (command, description) in TELEGRAM_MENU_COMMANDS {
        let handled = bot_native.contains(&command) || detect_command(&format!("/{command}"));
        assert!(
            handled,
            "/{command} is in the Telegram menu but nothing handles it"
        );
        assert!((1..=32).contains(&len16(command)));
        assert!(
            command
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        );
        assert!(len16(description) <= 256);
    }
    let names: Vec<&str> = TELEGRAM_MENU_COMMANDS.iter().map(|c| c.0).collect();
    for expected in ["campaign", "measure", "guardian"] {
        assert!(names.contains(&expected));
    }
    assert!(!names.contains(&"analyze"));
}

#[test]
fn registers_that_menu_with_telegram_on_connect_and_forwards_help_to_the_shared_command_handler() {
    run_virtual(async {
        let (api, channel) = setup();
        channel.connect().await.unwrap();
        let commands = array(TELEGRAM_MENU_COMMANDS.iter().map(|(command, description)| {
            obj([
                ("command", text(command)),
                ("description", text(description)),
            ])
        }));
        assert_eq!(
            api.bodies("setMyCommands"),
            [js(&obj([("commands", commands)]))]
        );

        let received = handler(&channel);
        message(&channel, &command_members("/help")).await;
        assert_eq!(api.of("sendMessage").len(), 1);
        assert_eq!(
            str_of(&api.of("sendMessage")[0], "parse_mode").as_deref(),
            Some(PARSE_MARKDOWN)
        );
        let got = received.borrow()[0].clone();
        assert_eq!(got.channel_type, ChannelType::Telegram);
        assert_eq!(got.text.to_string_lossy(), "/help");
    });
}

#[test]
fn claims_integer_chat_ids_including_negative_group_ids_and_nothing_else() {
    let (_, channel) = setup();
    assert_eq!(channel.claims_chat_id("123456789"), Some(true));
    assert_eq!(channel.claims_chat_id("-1001234567890"), Some(true));
    assert_eq!(
        channel.claims_chat_id("6f9619ff-8b86-d011-b42d-00c04fc964ff"),
        Some(false)
    );
    assert_eq!(channel.claims_chat_id("cli-local"), Some(false));
}

#[test]
fn does_not_claim_a_discord_snowflake_or_any_integer_past_what_it_can_address() {
    let (_, channel) = setup();
    assert!(channel.claims(&(1_u64 << 52).to_string()));
    assert!(!channel.claims("1203456789012345678"));
    assert!(!channel.claims("81384788765712384"));
    assert!(!channel.claims("-99999999999999999999"));
}
