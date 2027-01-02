//! `channels/discord/bot.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;
mod discord_common;

use std::cell::RefCell;
use std::rc::Rc;

use common::*;
use discord_common::*;
use sb_channels::channels::discord::bot::DiscordChannel;
use sb_channels::channels::discord::bot::client::*;
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelSender, IChannelStreaming,
    SendMarkdownOptions,
};
use sb_contracts::channels::channel_messages_interface::AttachmentType;
use sb_contracts::learning::feedback::response_attribution::{
    ReactionSource, ReactionTarget, ReactionType, ResponseAttribution, ResponseFeedbackPort,
};
use sb_js::JsString;
use sb_rt::{Task, date_now, start};

/// `beforeEach`: the allowlist of the original names options that do not exist, so it is empty.
fn setup() -> (Rc<World>, DiscordChannel) {
    let world = world(&[("channel123", "text")]);
    let bot = channel(&world, allow(&[], &[]), None);
    (world, bot)
}

fn units(text: &str) -> JsString {
    text.into()
}

/// A send that waits in the queue, as a promise.
fn queued(bot: &DiscordChannel, chat: &str, text: &str) -> Task<Result<(), AppError>> {
    let (bot, chat, text) = (bot.clone(), chat.to_owned(), units(text));
    start(async move { bot.send_text(&chat, &text).await })
}

#[test]
fn should_create_instance_with_required_params() {
    run_test(async {
        let (_world, bot) = setup();
        assert_eq!(bot.name(), "discord");
    });
}

#[test]
fn claims_channel_snowflakes_and_no_other_shape() {
    assert!(DiscordChannel::claims_chat_id("1203456789012345678"));
    assert!(DiscordChannel::claims_chat_id("81384788765712384"));
    for other in [
        "123456789",
        "-1001234567890",
        "6f9619ff-8b86-d011-b42d-00c04fc964ff",
        "cli-local",
    ] {
        assert!(!DiscordChannel::claims_chat_id(other), "{other}");
    }
}

#[test]
fn should_create_instance_with_slash_commands() {
    run_test(async {
        let (_world, bot) = setup();
        assert_eq!(bot.name(), "discord");
    });
}

#[test]
fn should_connect_and_set_is_connected() {
    run_test(async {
        let (_world, bot) = setup();
        bot.connect().await.unwrap();
        assert!(bot.is_healthy());
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn should_disconnect_and_set_is_connected_to_false() {
    run_test(async {
        let (_world, bot) = setup();
        bot.connect().await.unwrap();
        bot.disconnect().await.unwrap();
        assert!(!bot.is_healthy());
    });
}

#[test]
fn rejects_queued_messages_on_disconnect() {
    run_test(async {
        let (_world, bot) = setup();
        let pending = queued(&bot, "c1", "hi");
        bot.disconnect().await.unwrap();
        let error = pending.await.unwrap_err();
        assert_eq!(error.message, "Discord channel disconnected");
        assert_eq!(bot.queue_len(), 0);
    });
}

#[test]
fn rejects_retry_pending_messages_and_clears_their_timers_on_disconnect() {
    run_test(async {
        let (world, bot) = setup();
        bot.connect().await.unwrap();
        for _ in 0..3 {
            world.plan("send:channel123", Step::Fail(AppError::new("transient")));
        }
        let pending = queued(&bot, "channel123", "hi");
        pass(150.0).await;
        assert_eq!(bot.retry_timer_count(), 1);
        assert!(!pending.is_settled());

        bot.disconnect().await.unwrap();

        let error = pending.await.unwrap_err();
        assert_eq!(error.message, "Discord channel disconnected");
        assert_eq!(bot.retry_timer_count(), 0);
        pass(10_000.0).await;
        assert_eq!(calls_of("send").len(), 1);
    });
}

#[test]
fn should_send_text_message() {
    run_test(async {
        let (_world, bot) = setup();
        bot.connect().await.unwrap();
        bot.send_text("channel123", &units("Hello World"))
            .await
            .unwrap();
        assert_eq!(calls_of("send"), [r#"send channel123 "Hello World""#]);
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn splits_a_2000_char_text_message_into_multiple_chunks_instead_of_truncating() {
    run_test(async {
        let (_world, bot) = setup();
        bot.connect().await.unwrap();
        bot.send_text("channel123", &units(&"x".repeat(5000)))
            .await
            .unwrap();
        let sent = calls_of("send");
        assert!(sent.len() > 1);
        let mut total = 0;
        for line in sent {
            let chunk = line
                .strip_prefix("send channel123 \"")
                .and_then(|l| l.strip_suffix('"'))
                .unwrap();
            assert!(chunk.chars().all(|c| c == 'x'));
            assert!(sb_js::len16(chunk) <= 2000);
            total += sb_js::len16(chunk);
        }
        assert_eq!(total, 5000);
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn should_send_markdown_message() {
    run_test(async {
        let (_world, bot) = setup();
        bot.connect().await.unwrap();
        bot.send_markdown("channel123", &units("**Bold** text"), None)
            .await
            .unwrap();
        assert_eq!(calls_of("send").len(), 1);
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn should_send_typing_indicator() {
    run_test(async {
        let (_world, bot) = setup();
        bot.connect().await.unwrap();
        bot.send_typing_indicator("channel123").await.unwrap();
        assert_eq!(calls_of("typing"), ["typing channel123"]);
        bot.disconnect().await.unwrap();
    });
}

fn confirm(user: Option<&str>, details: Option<&str>) -> ConfirmationRequest {
    ConfirmationRequest {
        chat_id: "channel123".to_owned(),
        user_id: user.map(str::to_owned),
        question: units("Confirm?"),
        options: vec![units("Yes"), units("No")],
        details: details.map(|d| units(d).into()),
    }
}

fn asked(bot: &DiscordChannel, request: ConfirmationRequest) -> Task<Result<JsString, AppError>> {
    let bot = bot.clone();
    start(async move { bot.request_confirmation(request).await })
}

#[test]
fn should_send_confirmation_request() {
    run_test(async {
        let (_world, bot) = setup();
        bot.connect().await.unwrap();
        let promise = asked(&bot, confirm(None, Some("Additional details")));
        assert!(!promise.is_settled());
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn binds_confirmation_buttons_to_the_original_requester_when_user_id_is_provided() {
    run_test(async {
        let world = world(&[("channel123", "text")]);
        let bot = channel(&world, allow(&["allowed123", "allowed456"], &[]), None);
        bot.connect().await.unwrap();
        let promise = asked(&bot, confirm(Some("allowed123"), None));
        pass(25.0).await;
        let ids = bot.pending_confirmation_ids();
        assert_eq!(ids.len(), 1);

        let click = InteractionKind::Button {
            custom_id: format!("{}:0", ids[0]),
        };
        interact(&world, "channel123", "allowed456", None, click);
        turns().await;

        assert_eq!(
            calls_of("ireply"),
            [
                r#"ireply i1 {"content":"Only the original requester can respond to this confirmation.","ephemeral":true}"#
            ]
        );
        assert_eq!(bot.pending_confirmation_ids(), ids);

        bot.disconnect().await.unwrap();
        assert_eq!(promise.await.unwrap().to_string_lossy(), "timeout");
    });
}

#[test]
fn should_start_streaming_message() {
    run_test(async {
        let (_world, bot) = setup();
        bot.connect().await.unwrap();
        let id = bot.start_streaming_message("channel123").await.unwrap();
        assert!(id.is_some());
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn should_update_streaming_message() {
    run_test(async {
        let (_world, bot) = setup();
        bot.connect().await.unwrap();
        let id = bot.start_streaming_message("channel123").await.unwrap();
        let id = id.unwrap();
        bot.update_streaming_message("channel123", &id, &units("Updated text"))
            .await
            .unwrap();
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn should_finalize_streaming_message() {
    run_test(async {
        let (_world, bot) = setup();
        bot.connect().await.unwrap();
        let id = bot.start_streaming_message("channel123").await.unwrap();
        let id = id.unwrap();
        bot.finalize_streaming_message("channel123", &id, &units("Final text"))
            .await
            .unwrap();
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn should_create_thread() {
    run_test(async {
        let (_world, bot) = setup();
        bot.connect().await.unwrap();
        let id = bot
            .create_thread("channel123", &units("Test Thread"), None)
            .await
            .unwrap();
        // The stand-in names a thread after its channel.
        assert_eq!(id, "t-channel123");
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn should_create_thread_with_options() {
    run_test(async {
        let (_world, bot) = setup();
        bot.connect().await.unwrap();
        // The original's `reason` is read by nothing.
        let id = bot
            .create_thread("channel123", &units("Test Thread"), Some(1440.0))
            .await
            .unwrap();
        assert!(!id.is_empty());
        bot.disconnect().await.unwrap();
    });
}

fn thread_setup() -> (Rc<World>, DiscordChannel) {
    let world = world(&[("thread123", "thread")]);
    let bot = channel(&world, allow(&[], &[]), None);
    (world, bot)
}

#[test]
fn should_send_in_thread() {
    run_test(async {
        let (_world, bot) = thread_setup();
        bot.connect().await.unwrap();
        bot.send_in_thread("thread123", &units("Thread message"), false)
            .await
            .unwrap();
        assert_eq!(calls_of("send"), [r#"send thread123 "Thread message""#]);
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn should_send_markdown_in_thread() {
    run_test(async {
        let (_world, bot) = thread_setup();
        bot.connect().await.unwrap();
        bot.send_in_thread("thread123", &units("**Bold**"), true)
            .await
            .unwrap();
        assert_eq!(calls_of("send").len(), 1);
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn should_set_message_handler() {
    run_test(async {
        let (_world, bot) = setup();
        let _ = keeping(&bot);
        let _ = keeping(&bot);
    });
}

// ─── attachment extraction ───────────────────────────────────────────────────

fn attachments_setup() -> (Rc<World>, DiscordChannel) {
    let world = world(&[]);
    let media = Rc::new(Permissive(world.clone()));
    let bot = channel(&world, allow(&["allowed123"], &[]), Some(media));
    (world, bot)
}

fn downloads(world: &Rc<World>, url: &str, data: &[u8], mime: &str) {
    world
        .downloads
        .borrow_mut()
        .insert(url.to_owned(), (data.to_vec(), mime.to_owned()));
}

#[test]
fn should_pass_attachments_undefined_when_message_has_no_attachments() {
    run_test(async {
        let (world, bot) = attachments_setup();
        let got = keeping(&bot);
        say(&world, "allowed123", None, "hello", Vec::new());
        turns().await;
        assert_eq!(got.borrow().len(), 1);
        assert_eq!(got.borrow()[0].attachments, None);
    });
}

#[test]
fn should_authorize_regular_messages_via_allowed_discord_role_ids() {
    run_test(async {
        let world = world(&[]);
        let bot = channel(&world, allow(&[], &["role123"]), None);
        let got = keeping(&bot);
        say(
            &world,
            "unlisted-user",
            Some(&["role123"]),
            "hello",
            Vec::new(),
        );
        turns().await;
        assert_eq!(got.borrow().len(), 1);
    });
}

/// One attachment, as the handler gets the message.
async fn one(
    name: Option<&str>,
    url: &str,
    mime: Option<&str>,
    size: f64,
    download: Option<(&[u8], &str)>,
) -> Vec<sb_contracts::channels::channel_messages_interface::Attachment> {
    let (world, bot) = attachments_setup();
    let got = keeping(&bot);
    if let Some((data, mime)) = download {
        downloads(&world, url, data, mime);
    }
    say(
        &world,
        "allowed123",
        None,
        "hello",
        vec![attached(name, url, mime, size)],
    );
    turns().await;
    assert_eq!(got.borrow().len(), 1);
    let attachments = got.borrow()[0].attachments.clone().unwrap();
    assert_eq!(attachments.len(), 1);
    attachments
}

#[test]
fn should_extract_image_attachment() {
    run_test(async {
        let url = "https://cdn.discord.com/photo.png";
        let found = one(Some("photo.png"), url, Some("image/png"), 12345.0, None).await;
        let a = &found[0];
        assert_eq!(a.r#type, AttachmentType::Image);
        assert_eq!(a.name, "photo.png");
        assert_eq!(a.url.as_deref(), Some(url));
        assert_eq!(a.mime_type.as_deref(), Some("image/png"));
        assert_eq!(a.size, Some(12345.0));
        assert_eq!(a.data, None);
    });
}

#[test]
fn should_extract_video_attachment() {
    run_test(async {
        let url = "https://cdn.discord.com/clip.mp4";
        let found = one(Some("clip.mp4"), url, Some("video/mp4"), 999_999.0, None).await;
        assert_eq!(found[0].r#type, AttachmentType::Video);
    });
}

#[test]
fn should_extract_audio_attachment() {
    run_test(async {
        let url = "https://cdn.discord.com/voice.ogg";
        let found = one(Some("voice.ogg"), url, Some("audio/ogg"), 5000.0, None).await;
        assert_eq!(found[0].r#type, AttachmentType::Audio);
    });
}

#[test]
fn should_default_to_document_type_for_unknown_content_types() {
    run_test(async {
        let url = "https://cdn.discord.com/data.zip";
        let download = Some((&b"PK"[..], "application/zip"));
        let found = one(
            Some("data.zip"),
            url,
            Some("application/zip"),
            50_000.0,
            download,
        )
        .await;
        assert_eq!(found[0].r#type, AttachmentType::Document);
    });
}

#[test]
fn should_handle_null_content_type_as_document() {
    run_test(async {
        let url = "https://cdn.discord.com/unknown";
        let download = Some((&b"raw"[..], "application/octet-stream"));
        let found = one(None, url, None, 100.0, download).await;
        let a = &found[0];
        assert_eq!(a.r#type, AttachmentType::Document);
        assert_eq!(a.name, "attachment");
        assert_eq!(a.url.as_deref(), Some(url));
        assert_eq!(a.mime_type, None);
        assert_eq!(a.size, Some(100.0));
        assert_eq!(a.data.as_deref(), Some(&b"raw"[..]));
    });
}

#[test]
fn should_extract_multiple_attachments_of_mixed_types() {
    run_test(async {
        let (world, bot) = attachments_setup();
        let got = keeping(&bot);
        let base = "https://cdn.discord.com/";
        downloads(
            &world,
            &format!("{base}readme.txt"),
            b"read me",
            "text/plain",
        );
        let files = [
            ("photo.jpg", "image/jpeg", 1000.0),
            ("readme.txt", "text/plain", 200.0),
            ("song.mp3", "audio/mpeg", 3000.0),
        ]
        .map(|(name, mime, size)| attached(Some(name), &format!("{base}{name}"), Some(mime), size));
        say(&world, "allowed123", None, "hello", files.to_vec());
        turns().await;
        let kinds: Vec<AttachmentType> = got.borrow()[0]
            .attachments
            .as_ref()
            .unwrap()
            .iter()
            .map(|a| a.r#type)
            .collect();
        assert_eq!(
            kinds,
            [
                AttachmentType::Image,
                AttachmentType::Document,
                AttachmentType::Audio
            ]
        );
    });
}

// ─── auth ────────────────────────────────────────────────────────────────────

#[test]
fn should_check_user_authorization() {
    run_test(async {
        let auth = allow(&["user123"], &[]);
        assert!(auth.is_discord_user_allowed("user123", &[]).unwrap());
        assert!(!auth.is_discord_user_allowed("user456", &[]).unwrap());
    });
}

fn roles(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn should_check_role_authorization() {
    run_test(async {
        let auth = allow(&[], &["admin"]);
        assert!(
            auth.is_discord_user_allowed("any", &roles(&["admin", "user"]))
                .unwrap()
        );
        assert!(
            !auth
                .is_discord_user_allowed("any", &roles(&["user"]))
                .unwrap()
        );
    });
}

#[test]
fn should_allow_if_user_id_matches_regardless_of_roles() {
    run_test(async {
        let auth = allow(&["special"], &["admin"]);
        assert!(
            auth.is_discord_user_allowed("special", &roles(&["user"]))
                .unwrap()
        );
    });
}

#[test]
fn authorizes_slash_commands_via_discord_role_ids_carried_on_the_interaction_member() {
    run_test(async {
        let world = world(&[]);
        let bot = channel(&world, allow(&[], &["role123"]), None);
        let got = keeping(&bot);
        interact(
            &world,
            "channel123",
            "unlisted-user",
            Some(&["role123"]),
            ask("Role gated question"),
        );
        turns().await;
        assert_eq!(calls_of("idefer").len(), 1);
        let got = got.borrow();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].chat_id, "channel123");
        assert_eq!(got[0].user_id, "unlisted-user");
        assert_eq!(got[0].text.to_string_lossy(), "Role gated question");
    });
}

// ─── reaction feedback (LRN-10) ──────────────────────────────────────────────

struct Reactions {
    world: Rc<World>,
    bot: DiscordChannel,
}

impl Reactions {
    fn new() -> Self {
        let world = world(&[]);
        let bot = channel(&world, allow(&["listed-user"], &["trusted-role"]), None);
        bot.set_feedback_handler(Some(Rc::new(Feedback {
            react: true,
            mask_time: false,
        })));
        Self { world, bot }
    }

    async fn react(&self, members: &[(&str, &str)], user: &str) {
        let members = members
            .iter()
            .map(|(id, role)| ((*id).to_owned(), vec![(*role).to_owned()]))
            .collect::<std::collections::HashMap<_, _>>();
        let guild = FakeGuild {
            world: self.world.clone(),
            cached: members.clone(),
            members,
        };
        self.world.emit(ClientEvent::ReactionAdd {
            reaction: Rc::new(FakeReaction {
                world: self.world.clone(),
                partial: false,
                emoji: Some("\u{1F44E}".to_owned()),
                message: "msg-1".to_owned(),
                channel: "channel-1".to_owned(),
                guild: Some(Rc::new(guild)),
            }),
            user_id: user.to_owned(),
            user_bot: false,
        });
        turns().await;
    }
}

#[test]
fn ignores_a_reaction_from_a_member_the_channel_does_not_accept() {
    run_test(async {
        let reactions = Reactions::new();
        let members = [("stranger", "everyone")];
        reactions.react(&members, "stranger").await;
        reactions.react(&members, "not-a-member").await;
        assert_eq!(calls_of("react"), Vec::<String>::new());
        reactions.bot.disconnect().await.unwrap();
    });
}

#[test]
fn counts_a_reaction_from_an_allowlisted_user_or_an_allowlisted_role() {
    run_test(async {
        let reactions = Reactions::new();
        let members = [("role-holder", "trusted-role")];
        reactions.react(&members, "listed-user").await;
        reactions.react(&members, "role-holder").await;
        let target = r#"{"chatId":"channel-1","messageRef":"msg-1"}"#;
        assert_eq!(
            calls_of("react"),
            ["listed-user", "role-holder"]
                .map(|user| format!("react thumbs_down {target} {user} reaction"))
        );
        reactions.bot.disconnect().await.unwrap();
    });
}

// ─── responses by message id (LRN-20b) ───────────────────────────────────────

type Recorded = Rc<RefCell<Vec<(String, String, ResponseAttribution)>>>;

struct Keep(Recorded);

impl ResponseFeedbackPort for Keep {
    fn record_response(&self, chat_id: &str, message_ref: &str, attribution: ResponseAttribution) {
        self.0
            .borrow_mut()
            .push((chat_id.to_owned(), message_ref.to_owned(), attribution));
    }

    fn react(
        &self,
        _: ReactionType,
        _: ReactionTarget,
        _: Option<&str>,
        _: ReactionSource,
    ) -> bool {
        false
    }
}

fn recording() -> (DiscordChannel, Recorded) {
    let world = world(&[("chan-1", "text")]);
    let bot = channel(&world, allow(&[], &[]), None);
    let recorded = Recorded::default();
    bot.set_feedback_handler(Some(Rc::new(Keep(recorded.clone()))));
    (bot, recorded)
}

fn attribution(instincts: &[&str], run: &str, requester: Option<&str>) -> ResponseAttribution {
    ResponseAttribution {
        instinct_ids: roles(instincts),
        warned_rules: Vec::new(),
        run_id: Some(run.to_owned()),
        requester_user_id: requester.map(str::to_owned),
    }
}

fn with(attribution: &ResponseAttribution) -> Option<SendMarkdownOptions> {
    Some(SendMarkdownOptions {
        response_attribution: Some(attribution.clone()),
    })
}

#[test]
fn records_each_chunks_message_id_with_the_response_attribution_and_plain_sends_not_at_all() {
    run_test(async {
        let (bot, recorded) = recording();
        bot.connect().await.unwrap();
        let attributed = attribution(&["instinct-a"], "run-1", Some("u1"));
        // Longer than one Discord message: sent as two.
        bot.send_markdown("chan-1", &units(&"a ".repeat(1500)), with(&attributed))
            .await
            .unwrap();
        assert_eq!(calls_of("send").len(), 2);
        let each = |id: &str| ("chan-1".to_owned(), id.to_owned(), attributed.clone());
        assert_eq!(*recorded.borrow(), [each("m1"), each("m2")]);

        bot.send_markdown("chan-1", &units("a notice"), None)
            .await
            .unwrap();
        assert_eq!(calls_of("send").len(), 3);
        assert_eq!(recorded.borrow().len(), 2);
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn carries_the_attribution_from_send_markdown_to_the_queued_send() {
    run_test(async {
        let (bot, recorded) = recording();
        bot.connect().await.unwrap();
        let attributed = attribution(&[], "run-2", None);
        bot.send_markdown("chan-1", &units("answer"), with(&attributed))
            .await
            .unwrap();
        assert_eq!(
            *recorded.borrow(),
            [("chan-1".to_owned(), "m1".to_owned(), attributed)]
        );
        bot.disconnect().await.unwrap();
    });
}

// ─── the queue (characterization) ────────────────────────────────────────────

fn queue_setup() -> (Rc<World>, DiscordChannel) {
    let world = world(&[("A", "text"), ("B", "text"), ("C", "text"), ("ch1", "text")]);
    let bot = channel(&world, allow(&["u1"], &[]), None);
    (world, bot)
}

#[test]
fn fifo_process_queued_message_is_called_in_enqueue_order() {
    run_test(async {
        let (_world, bot) = queue_setup();
        let sends = ["A", "B", "C"].map(|chat| queued(&bot, chat, chat));
        bot.process_message_queue().await;
        for send in sends {
            send.await.unwrap();
        }
        assert_eq!(calls_of("fetch"), ["fetch A", "fetch B", "fetch C"]);
        assert_eq!(bot.queue_len(), 0);
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn timeout_eviction_enqueued_items_are_rejected_when_they_exceed_message_timeout_ms() {
    run_test(async {
        let (world, bot) = queue_setup();
        // A send that hangs holds the queue while the next one grows old.
        world.plan("send:A", Step::Hang);
        let first = queued(&bot, "A", "slow");
        pass(150.0).await;
        let stale = queued(&bot, "ch1", "stale");
        let began = date_now();
        pass(31_000.0).await;
        assert!(date_now() - began >= 31_000.0);
        world.gates.release("send:A", None);
        first.await.unwrap();
        pass(150.0).await;

        let error = stale.await.unwrap_err();
        assert_eq!(error.message, "Message timed out after 30000ms");
        assert_eq!(bot.queue_len(), 0);
        assert_eq!(calls_of("fetch"), ["fetch A"]);
        bot.disconnect().await.unwrap();
    });
}

#[test]
fn disconnect_reject_pending_enqueued_item_is_rejected_on_disconnect() {
    run_test(async {
        let (_world, bot) = queue_setup();
        let pending = queued(&bot, "c1", "hi");
        bot.disconnect().await.unwrap();
        let error = pending.await.unwrap_err();
        assert_eq!(error.message, "Discord channel disconnected");
        assert_eq!(bot.queue_len(), 0);
    });
}

#[test]
fn retry_counter_after_a_transient_failure_the_item_is_parked_at_the_head_with_a_retry_timer() {
    run_test(async {
        let (world, bot) = queue_setup();
        world.plan("send:ch1", Step::Fail(AppError::new("transient")));
        let _pending = queued(&bot, "ch1", "x");
        bot.process_message_queue().await;
        assert_eq!(bot.queue_len(), 1);
        assert_eq!(bot.retry_timer_count(), 1);
        bot.disconnect().await.unwrap();
    });
}
