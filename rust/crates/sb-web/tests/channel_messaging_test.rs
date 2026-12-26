//! `channel.test.ts`: monitor command ownership, inbound message limits, heartbeat,
//! confirmations, delivery, the gate decision, attachment validation, rate limit cleanup,
//! response attribution and shutdown.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::TempDir;
use common::web::{Setup, TestPortal, Ws, close_socket, handshake, session_with, until};
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver,
    IChannelRichMessaging, IChannelSender, IChannelStreaming, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::channels::channel_messages_interface::{
    AttachmentType, ChannelType, IncomingMessage, MAX_INCOMING_TEXT_LENGTH,
};
use sb_contracts::learning::feedback::response_attribution::{
    ReactionSource, ReactionTarget, ReactionType, ResponseAttribution, ResponseFeedbackPort,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::{JsString, len16};
use sb_web::channels::web::channel::{WebChannel, WebChannelOptions};
use serde_json::{Value, json};

fn portal() -> TestPortal {
    TestPortal::new(Setup::default())
}

/// A socket that has its temporary `connected` frame: `handleWsConnection`.
async fn open(portal: &TestPortal) -> (Ws, String, String) {
    let ws = Ws::open(portal.port).await;
    let first = ws.messages().remove(0);
    let text = |key: &str| first[key].as_str().unwrap().to_owned();
    let (chat_id, token) = (text("chatId"), text("reconnectToken"));
    (ws, chat_id, token)
}

// ─── monitor command ownership ───────────────────────────────────────────────

type Emitted = Rc<RefCell<Vec<(String, Value)>>>;

/// `setWorkspaceBusEmitter(vi.fn().mockReturnValue(reply))`.
fn emitter(channel: &WebChannel, reply: Option<bool>) -> Emitted {
    let calls: Emitted = Rc::default();
    let seen = calls.clone();
    channel.set_workspace_bus_emitter(Some(Rc::new(move |name, data| {
        let data = serde_json::from_str(&sb_js::json::stringify(&data).unwrap()).unwrap();
        seen.borrow_mut().push((name.to_owned(), data));
        reply
    })));
    calls
}

/// `taskId => taskId === task ? owner : null`, or every task's owner when `task` is `None`.
fn owner_resolver(channel: &WebChannel, task: Option<&'static str>, owner: String) {
    channel.set_task_owner_resolver(Rc::new(move |asked| {
        let found = task.is_none_or(|task| asked == task).then(|| owner.clone());
        let answer: LocalFuture<'static, Result<Option<String>, AppError>> =
            Box::pin(async move { Ok(found) });
        answer
    }));
}

/// A live socket that identified itself, and its chat.
async fn identified(portal: &TestPortal) -> (Ws, String) {
    let session = session_with(portal.port, &json!({ "type": "session_init" })).await;
    (session.ws, session.chat_id)
}

/// Sends a frame that acts, and lets what it started run.
async fn act(ws: &Ws, payload: Value) {
    ws.send_and_sync(&payload).await;
    sb_rt::sleep(20.0).await;
}

async fn rejects_cross_chat(kind: &str) {
    let portal = portal();
    let emitted = emitter(&portal.channel, None);
    owner_resolver(&portal.channel, None, "other-chat".to_owned());
    let (ws, _) = identified(&portal).await;
    act(
        &ws,
        json!({
            "type": kind,
            "taskId": "task-1",
            "rootId": "root-1",
            "nodeId": "node-1",
            "newStatus": "blocked",
        }),
    )
    .await;
    assert!(emitted.borrow().is_empty(), "{:?}", emitted.borrow());
}

#[test]
fn rejects_cross_chat_monitor_retry_actions() {
    sb_rt::run(async {
        let portal = portal();
        let emitted = emitter(&portal.channel, None);
        owner_resolver(&portal.channel, Some("task-1"), "other-chat".to_owned());
        let (ws, _) = identified(&portal).await;
        act(
            &ws,
            json!({ "type": "monitor:retry_task", "taskId": "task-1", "rootId": "root-1" }),
        )
        .await;
        assert!(emitted.borrow().is_empty());
    })
    .unwrap();
}

#[test]
fn allows_owned_monitor_retry_actions() {
    sb_rt::run(async {
        let portal = portal();
        let emitted = emitter(&portal.channel, None);
        // A frame that acts comes from a socket that identified itself (round 13 #9).
        let (ws, chat_id) = identified(&portal).await;
        owner_resolver(&portal.channel, Some("task-1"), chat_id);
        act(
            &ws,
            json!({ "type": "monitor:retry_task", "taskId": "task-1", "rootId": "root-1" }),
        )
        .await;
        let emitted = emitted.borrow();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].0, "monitor:retry_task");
        assert_eq!(emitted[0].1["taskId"], "task-1");
        assert_eq!(emitted[0].1["rootId"], "root-1");
    })
    .unwrap();
}

#[test]
fn rejects_cross_chat_monitor_move_task_actions() {
    sb_rt::run(rejects_cross_chat("monitor:move_task")).unwrap();
}

#[test]
fn rejects_cross_chat_monitor_resume_task_actions() {
    sb_rt::run(rejects_cross_chat("monitor:resume_task")).unwrap();
}

#[test]
fn rejects_cross_chat_monitor_cancel_task_actions() {
    sb_rt::run(rejects_cross_chat("monitor:cancel_task")).unwrap();
}

#[test]
fn rejects_cross_chat_monitor_skip_task_actions() {
    sb_rt::run(rejects_cross_chat("monitor:skip_task")).unwrap();
}

#[test]
fn rejects_cross_chat_monitor_approve_gate_actions() {
    sb_rt::run(rejects_cross_chat("monitor:approve_gate")).unwrap();
}

#[test]
fn rejects_cross_chat_monitor_reject_gate_actions() {
    sb_rt::run(rejects_cross_chat("monitor:reject_gate")).unwrap();
}

// ─── inbound message limits ──────────────────────────────────────────────────

type Routed = Rc<RefCell<Vec<IncomingMessage>>>;

fn handler(channel: &WebChannel) -> Routed {
    let routed: Routed = Rc::default();
    let seen = routed.clone();
    channel.on_message(Rc::new(move |message| {
        seen.borrow_mut().push(message);
        let done: LocalFuture<'static, Result<(), AppError>> = Box::pin(async { Ok(()) });
        done
    }));
    routed
}

#[test]
fn uses_the_verified_web_profile_identity_as_the_message_user_id() {
    sb_rt::run(async {
        let portal = portal();
        let routed = handler(&portal.channel);
        let session = session_with(portal.port, &json!({ "type": "session_init" })).await;
        let profile_id = session.connected["profileId"].as_str().unwrap();
        let profile_token = session.connected["profileToken"].as_str().unwrap();

        act(
            &session.ws,
            json!({
                "type": "message",
                "text": "hello",
                "profileId": profile_id,
                "profileToken": profile_token,
            }),
        )
        .await;

        let routed = routed.borrow();
        assert_eq!(routed.len(), 1);
        assert_eq!(routed[0].channel_type, ChannelType::Web);
        assert_eq!(routed[0].user_id, profile_id);
    })
    .unwrap();
}

#[test]
fn acknowledges_inbound_websocket_messages_as_soon_as_they_are_accepted() {
    sb_rt::run(async {
        let portal = portal();
        let routed = handler(&portal.channel);
        let (ws, _, _) = open(&portal).await;

        act(
            &ws,
            json!({ "type": "message", "clientMessageId": "client-msg-1", "text": "hello" }),
        )
        .await;

        assert!(
            ws.of_type("message_received")
                .iter()
                .any(|m| m["clientMessageId"] == "client-msg-1")
        );
        assert!(routed.borrow().iter().any(|m| m.text == "hello"));
    })
    .unwrap();
}

#[test]
fn restores_the_same_durable_web_identity_after_a_process_restart() {
    sb_rt::run(async {
        let dir = TempDir::new("strada-web-channel-");
        let db_path = dir.join("web-identities.db");
        let setup = || Setup {
            options: WebChannelOptions {
                identity_db_path: Some(db_path.clone()),
                ..Default::default()
            },
            ..Default::default()
        };
        let first = TestPortal::new(setup());
        let session = session_with(first.port, &json!({ "type": "session_init" })).await;
        let profile_id = session.connected["profileId"].as_str().unwrap().to_owned();
        let profile_token = session.connected["profileToken"].clone();

        let second = TestPortal::new(setup());
        let routed = handler(&second.channel);
        let (socket, _, _) = open(&second).await;
        handshake(
            &socket,
            &json!({
                "type": "session_init",
                "profileId": profile_id,
                "profileToken": profile_token,
            }),
        )
        .await;
        act(&socket, json!({ "type": "message", "text": "hello again" })).await;

        assert!(
            routed
                .borrow()
                .iter()
                .any(|m| m.channel_type == ChannelType::Web && m.user_id == profile_id)
        );
        first.channel.disconnect().await.unwrap();
        second.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn truncates_oversized_websocket_text_before_routing_it() {
    sb_rt::run(async {
        let portal = portal();
        let routed = handler(&portal.channel);
        let (ws, _, _) = open(&portal).await;

        let text = "b".repeat(MAX_INCOMING_TEXT_LENGTH + 25);
        act(&ws, json!({ "type": "message", "text": text })).await;

        let text = routed.borrow()[0].text.clone();
        assert!(len16(&text.to_string_lossy()) <= MAX_INCOMING_TEXT_LENGTH);
        let text = text.to_string_lossy();
        assert!(text.starts_with("bbbb"));
        // The cap must be self-disclosing: the routed text carries the marker.
        assert!(text.contains("[TRUNCATED: "));
    })
    .unwrap();
}

/// A `message` frame with one attachment of the bytes `voice`.
fn voice(name: &str, mime: &str) -> Value {
    json!({
        "type": "message",
        "clientMessageId": "client-msg-voice",
        "text": "(voice message)",
        "attachments": [{ "name": name, "type": mime, "data": "dm9pY2U=" }],
    })
}

#[test]
fn accepts_codec_qualified_recorder_audio_and_normalizes_the_mime_type() {
    sb_rt::run(async {
        let portal = portal();
        let routed = handler(&portal.channel);
        let (ws, _, _) = open(&portal).await;

        act(&ws, voice("voice.webm", "audio/webm;codecs=opus")).await;

        let routed = routed.borrow();
        assert_eq!(routed.len(), 1);
        assert_eq!(routed[0].text, "(voice message)");
        let attachments = routed[0].attachments.as_ref().unwrap();
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0].r#type, AttachmentType::Audio);
        assert_eq!(attachments[0].mime_type.as_deref(), Some("audio/webm"));
        assert_eq!(attachments[0].name, "voice.webm");
    })
    .unwrap();
}

fn texts(ws: &Ws) -> Vec<String> {
    ws.of_type("text")
        .iter()
        .map(|m| m["text"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn does_not_route_placeholder_only_messages_when_every_attachment_is_rejected() {
    sb_rt::run(async {
        let portal = portal();
        let routed = handler(&portal.channel);
        let (ws, _, _) = open(&portal).await;

        act(&ws, voice("voice.wma", "audio/x-ms-wma")).await;

        assert!(routed.borrow().is_empty());
        assert!(
            ws.of_type("message_received")
                .iter()
                .any(|m| m["clientMessageId"] == "client-msg-voice")
        );
        // WEB-3: the gate's own reason, not the generic one.
        let reason = r#"File "voice.wma" was rejected: Unsupported media type: audio/x-ms-wma."#;
        assert!(texts(&ws).contains(&reason.to_owned()), "{:?}", texts(&ws));
    })
    .unwrap();
}

// ─── heartbeat ───────────────────────────────────────────────────────────────

#[test]
fn pings_live_clients_and_terminates_one_that_stops_responding_to_pongs() {
    sb_rt::run(async {
        let portal = portal();
        let (ws, _, _) = open(&portal).await;

        // Tick 1: client is alive → it gets pinged and isAlive is cleared.
        portal.channel.test_heartbeat_tick();
        until("ping 1", || ws.pings() == 1).await;
        assert!(!ws.ended());

        // Client responds with a pong → stays alive through the next tick.
        ws.sync().await;
        ws.go_silent();
        portal.channel.test_heartbeat_tick();
        until("ping 2", || ws.pings() == 2).await;
        assert!(!ws.ended());

        // No pong this round: the next tick finds isAlive=false and terminates it.
        portal.channel.test_heartbeat_tick();
        until("the termination", || ws.ended()).await;
        assert_eq!(ws.close_frame(), None);
    })
    .unwrap();
}

// ─── confirmations ───────────────────────────────────────────────────────────

fn question(chat_id: &str, text: &str, options: &[&str]) -> ConfirmationRequest {
    ConfirmationRequest {
        chat_id: chat_id.to_owned(),
        user_id: None,
        question: text.into(),
        options: options.iter().map(|o| JsString::from(*o)).collect(),
        details: None,
    }
}

type Answer = sb_rt::Task<Result<JsString, AppError>>;

/// `channel.requestConfirmation(...)`, not awaited.
fn ask(channel: &WebChannel, request: ConfirmationRequest) -> Answer {
    let channel = channel.clone();
    sb_rt::start(async move { channel.request_confirmation(request).await })
}

#[test]
fn resolves_immediately_as_timeout_when_no_live_socket_exists_does_not_block_for_5_min() {
    sb_rt::run(async {
        let (channel, _dir) = Setup::default().build();
        let request = question("ghost-chat", "Apply changes?", &["Yes", "No"]);
        let result = channel.request_confirmation(request).await.unwrap();

        assert_eq!(result, "timeout");
        // No pending confirmation should have been registered.
        assert_eq!(channel.test_pending_confirmations(), 0);
    })
    .unwrap();
}

#[test]
fn registers_a_pending_confirmation_when_a_live_socket_is_present() {
    sb_rt::run(async {
        let portal = portal();
        let (ws, chat_id, _) = open(&portal).await;

        let answer = ask(
            &portal.channel,
            question(&chat_id, "Apply changes?", &["Yes", "No"]),
        );
        ws.wait_type("confirmation").await;

        assert_eq!(portal.channel.test_pending_confirmations(), 1);
        assert!(answer.peek().is_none());
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

/// Asks "Deploy?" of `chat_id` and returns the answer with the id the socket was told.
async fn deploy(channel: &WebChannel, ws: &Ws, chat_id: &str) -> (Answer, String) {
    let answer = ask(channel, question(chat_id, "Deploy?", &["yes", "no"]));
    let frame = ws.wait_type("confirmation").await;
    (answer, frame["confirmId"].as_str().unwrap().to_owned())
}

fn response(confirm_id: &str, option: &str) -> Value {
    json!({ "type": "confirmation_response", "confirmId": confirm_id, "option": option })
}

fn ack(confirm_id: &str, status: &str) -> Value {
    json!({ "type": "confirmation_ack", "confirmId": confirm_id, "status": status })
}

fn acks_for(ws: &Ws, confirm_id: &str) -> Vec<String> {
    ws.of_type("confirmation_ack")
        .iter()
        .filter(|m| m["confirmId"] == confirm_id)
        .map(|m| m["status"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn keeps_the_pending_confirmation_through_a_disconnect_and_resolves_it_with_the_answer_given_after_reconnect()
 {
    sb_rt::run(async {
        let portal = portal();
        let (first, chat_id, token) = open(&portal).await;
        let (answer, confirm_id) = deploy(&portal.channel, &first, &chat_id).await;

        close_socket(&portal.channel, &first, &chat_id).await;
        // Not cancelled: the 5-minute window is the only thing that expires it.
        assert_eq!(portal.channel.test_pending_confirmations(), 1);

        let (second, _, _) = open(&portal).await;
        second.send(&json!({ "type": "reconnect", "chatId": chat_id, "reconnectToken": token }));
        second.send(&response(&confirm_id, "yes"));

        assert_eq!(answer.await.unwrap(), "yes");
        second.sync().await;
        assert!(second.messages().contains(&ack(&confirm_id, "accepted")));
        assert_eq!(portal.channel.test_pending_confirmations(), 0);
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn answers_an_unknown_expired_confirmation_id_with_an_explicit_unknown_ack_instead_of_ignoring_it()
{
    sb_rt::run(async {
        let portal = portal();
        let (ws, _, _) = open(&portal).await;
        ws.send_and_sync(&response("gone-1", "yes")).await;
        assert!(ws.messages().contains(&ack("gone-1", "unknown")));
    })
    .unwrap();
}

const FIVE_MINUTES: u64 = 5 * 60 * 1000;

#[test]
fn still_resolves_timeout_when_the_5_minute_window_expires_with_no_answer_guard() {
    sb_rt::run(async {
        let portal = portal();
        let (ws, chat_id, _) = open(&portal).await;
        sb_rt::use_virtual_time();
        let (answer, _) = deploy(&portal.channel, &ws, &chat_id).await;
        close_socket(&portal.channel, &ws, &chat_id).await;
        sb_rt::pass_virtual_time(FIVE_MINUTES + 1);
        assert_eq!(answer.await.unwrap(), "timeout");
        assert_eq!(portal.channel.test_pending_confirmations(), 0);
    })
    .unwrap();
}

#[test]
fn acks_a_duplicate_reply_for_an_already_settled_id_as_accepted_and_settles_the_promise_once() {
    sb_rt::run(async {
        let portal = portal();
        let (ws, chat_id, _) = open(&portal).await;
        let (answer, confirm_id) = deploy(&portal.channel, &ws, &chat_id).await;

        ws.send(&response(&confirm_id, "yes"));
        assert_eq!(answer.await.unwrap(), "yes");
        // Replayed by the client after a lost ack.
        ws.send_and_sync(&response(&confirm_id, "yes")).await;

        assert_eq!(acks_for(&ws, &confirm_id), ["accepted", "accepted"]);
        assert_eq!(portal.channel.test_pending_confirmations(), 0);
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn sends_a_terminal_unknown_ack_to_the_client_when_the_5_minute_window_expires() {
    sb_rt::run(async {
        let portal = portal();
        let (ws, chat_id, _) = open(&portal).await;
        sb_rt::use_virtual_time();
        let (answer, confirm_id) = deploy(&portal.channel, &ws, &chat_id).await;

        sb_rt::pass_virtual_time(FIVE_MINUTES + 1);
        assert_eq!(answer.await.unwrap(), "timeout");
        ws.sync().await;
        assert!(ws.messages().contains(&ack(&confirm_id, "unknown")));
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn buffers_the_expiry_ack_for_an_offline_client_and_replays_it_on_reconnect() {
    sb_rt::run(async {
        let portal = portal();
        let (first, chat_id, token) = open(&portal).await;
        // Connected before the clock stops: a new connection cannot be accepted under virtual
        // time. It claims nothing until it sends `reconnect`.
        let (second, _, _) = open(&portal).await;
        sb_rt::use_virtual_time();
        let (answer, confirm_id) = deploy(&portal.channel, &first, &chat_id).await;

        // Drop the socket four minutes in: the confirmation expires a minute later while
        // the chat's reconnect lease (same 5-minute TTL) is still live.
        sb_rt::pass_virtual_time(4 * 60 * 1000);
        close_socket(&portal.channel, &first, &chat_id).await;
        sb_rt::pass_virtual_time(60 * 1000 + 1);
        assert_eq!(answer.await.unwrap(), "timeout");
        assert!(first.of_type("confirmation_ack").is_empty());

        second
            .send_and_sync(
                &json!({ "type": "reconnect", "chatId": chat_id, "reconnectToken": token }),
            )
            .await;
        assert!(second.messages().contains(&ack(&confirm_id, "unknown")));
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn a_first_reply_still_settles_the_confirmation_normally_with_a_single_accepted_ack_guard() {
    sb_rt::run(async {
        let portal = portal();
        let (ws, chat_id, _) = open(&portal).await;
        let (answer, confirm_id) = deploy(&portal.channel, &ws, &chat_id).await;

        ws.send(&response(&confirm_id, "no"));
        assert_eq!(answer.await.unwrap(), "no");
        ws.sync().await;
        assert_eq!(acks_for(&ws, &confirm_id), ["accepted"]);
        // A never-issued id is still "unknown", not "accepted".
        ws.send_and_sync(&response("never-issued", "yes")).await;
        assert_eq!(acks_for(&ws, "never-issued"), ["unknown"]);
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

/// Answers "no", then repeats the reply with `again`.
async fn repeated_reply(again: &str, expected: [&str; 2]) {
    let portal = portal();
    let (ws, chat_id, _) = open(&portal).await;
    let (answer, confirm_id) = deploy(&portal.channel, &ws, &chat_id).await;

    ws.send(&response(&confirm_id, "no"));
    assert_eq!(answer.await.unwrap(), "no");
    ws.send_and_sync(&response(&confirm_id, again)).await;

    assert_eq!(acks_for(&ws, &confirm_id), expected);
    let (size, settled) = portal.channel.test_settled_confirmations(&confirm_id);
    assert_eq!(size, 1);
    assert_eq!(settled, Some((chat_id, "no".to_owned())));
    portal.channel.disconnect().await.unwrap();
}

#[test]
fn acks_the_owner_re_sending_the_same_option_as_accepted_with_one_settlement_round_3_5() {
    sb_rt::run(repeated_reply("no", ["accepted", "accepted"])).unwrap();
}

#[test]
fn acks_the_owner_re_sending_a_different_option_as_unknown_and_keeps_the_settlement_round_3_5() {
    sb_rt::run(repeated_reply("yes", ["accepted", "unknown"])).unwrap();
}

#[test]
fn acks_another_chat_replying_to_a_settled_id_as_unknown_round_3_5() {
    sb_rt::run(async {
        let portal = portal();
        let (a, a_chat, _) = open(&portal).await;
        let (b, _, _) = open(&portal).await;
        let (answer, confirm_id) = deploy(&portal.channel, &a, &a_chat).await;

        a.send(&response(&confirm_id, "no"));
        assert_eq!(answer.await.unwrap(), "no");
        a.sync().await;
        b.send_and_sync(&response(&confirm_id, "no")).await;
        b.send_and_sync(&response(&confirm_id, "yes")).await;

        assert_eq!(acks_for(&a, &confirm_id), ["accepted"]);
        assert_eq!(acks_for(&b, &confirm_id), ["unknown", "unknown"]);
        let (_, settled) = portal.channel.test_settled_confirmations(&confirm_id);
        assert_eq!(settled, Some((a_chat, "no".to_owned())));
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

// ─── queued is not delivered ─────────────────────────────────────────────────

#[test]
fn says_whether_the_markdown_actually_left_not_merely_that_it_was_queued() {
    sb_rt::run(async {
        let portal = portal();
        let (ws, chat_id, _) = open(&portal).await;
        let channel = &portal.channel;

        // Connected: it left.
        let text = "Delivered while you were here.".into();
        assert!(channel.send_markdown_delivered(&chat_id, &text).await);

        // Offline: it is buffered for the next reconnect, and that is NOT delivery.
        close_socket(channel, &ws, &chat_id).await;
        let text = "Your game is ready.".into();
        assert!(!channel.send_markdown_delivered(&chat_id, &text).await);
        assert_eq!(channel.test_pending_delivery(&chat_id).unwrap().len(), 1);
    })
    .unwrap();
}

// ─── offline final delivery (BUG#7 2b) ───────────────────────────────────────

fn buffered(channel: &WebChannel, chat_id: &str) -> Vec<Value> {
    channel
        .test_pending_delivery(chat_id)
        .unwrap()
        .iter()
        .map(|f| serde_json::from_str(f).unwrap())
        .collect()
}

async fn markdown(channel: &WebChannel, chat_id: &str, text: &str) {
    channel
        .send_markdown(chat_id, &text.into(), None)
        .await
        .unwrap();
}

#[test]
fn buffers_an_answer_frame_dropped_while_offline_and_replays_it_on_reconnect_with_the_same_messageid()
 {
    sb_rt::run(async {
        let portal = portal();
        let (first, chat_id, token) = open(&portal).await;
        close_socket(&portal.channel, &first, &chat_id).await;

        markdown(&portal.channel, &chat_id, "Here is your answer.").await;

        let frames = buffered(&portal.channel, &chat_id);
        assert_eq!(frames.len(), 1);
        let buffered_id = frames[0]["messageId"].clone();
        assert!(buffered_id.is_string());

        let (second, _, _) = open(&portal).await;
        handshake(
            &second,
            &json!({ "type": "session_init", "chatId": chat_id, "reconnectToken": token }),
        )
        .await;

        let replayed = second.of_type("markdown");
        assert_eq!(replayed.len(), 1);
        assert_eq!(replayed[0]["text"], "Here is your answer.");
        // Same messageId → client dedups when it was also seen live.
        assert_eq!(replayed[0]["messageId"], buffered_id);
        assert!(portal.channel.test_pending_delivery(&chat_id).is_none());
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

/// Broadcasts `frames`, drops the socket and returns what its reconnect is sent.
async fn replay_after_reconnect(frames: &[Value]) -> Vec<Value> {
    let portal = portal();
    let (first, chat_id, token) = open(&portal).await;
    for frame in frames {
        portal.channel.broadcast_raw(&frame.to_string());
    }
    close_socket(&portal.channel, &first, &chat_id).await;

    let (second, _, _) = open(&portal).await;
    handshake(
        &second,
        &json!({ "type": "session_init", "chatId": chat_id, "reconnectToken": token }),
    )
    .await;
    portal.channel.disconnect().await.unwrap();
    second.messages()
}

fn monitor_frame(kind: &str, root: &str, extra: Value) -> Value {
    let mut payload = json!({ "rootId": root });
    payload
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    json!({ "type": kind, "payload": payload, "timestamp": 1 })
}

#[test]
fn replays_the_supervisors_failure_escalation_wave_and_abort_frames_on_reconnect_a_replayed_board_is_never_greener_than_the_live_one()
 {
    sb_rt::run(async {
        let frame = |kind: &str, extra: Value| monitor_frame(kind, "root-S", extra);
        let sent = replay_after_reconnect(&[
            frame("monitor:dag_init", json!({ "nodes": [{ "id": "n4" }] })),
            frame("supervisor:activated", json!({ "taskId": "t1", "nodeCount": 5 })),
            frame("supervisor:node_start", json!({ "nodeId": "n4", "provider": "p" })),
            // The negative/terminal frames.
            frame(
                "supervisor:node_failed",
                json!({ "nodeId": "n4", "error": "boom", "failureLevel": 2, "nextAction": "escalate" }),
            ),
            frame(
                "supervisor:escalation",
                json!({ "nodeId": "n4", "fromProvider": "a", "toProvider": "b", "reason": "boom" }),
            ),
            frame(
                "supervisor:wave_done",
                json!({ "waveIndex": 0, "results": [{ "nodeId": "n4", "status": "failed" }] }),
            ),
            frame("supervisor:verify_start", json!({ "nodeId": "n2" })),
            frame("supervisor:verify_done", json!({ "nodeId": "n2", "verdict": "pass" })),
            frame("supervisor:aborted", json!({ "taskId": "t1", "reason": "budget" })),
        ])
        .await;

        let types: Vec<&str> = sent.iter().map(|m| m["type"].as_str().unwrap()).collect();
        for expected in [
            "supervisor:node_start",
            "supervisor:node_failed",
            "supervisor:escalation",
            "supervisor:wave_done",
            "supervisor:verify_start",
            "supervisor:verify_done",
            "supervisor:aborted",
        ] {
            assert!(types.contains(&expected), "expected {expected} to be replayed");
        }
        // Order within the root is preserved.
        let at = |kind: &str| types.iter().position(|t| *t == kind).unwrap();
        assert!(at("supervisor:node_failed") > at("supervisor:node_start"));
    })
    .unwrap();
}

#[test]
fn replays_every_retained_dag_roots_board_on_reconnect_bug_5_p1_not_just_the_newest() {
    sb_rt::run(async {
        let update = |root: &str, status: &str| {
            monitor_frame(
                "monitor:task_update",
                root,
                json!({ "updates": { "status": status } }),
            )
        };
        let init = |root: &str, node: &str| {
            monitor_frame(
                "monitor:dag_init",
                root,
                json!({ "nodes": [{ "id": node }] }),
            )
        };
        let sent = replay_after_reconnect(&[
            init("root-A", "a1"),
            update("root-A", "completed"),
            init("root-B", "b1"),
            update("root-B", "executing"),
        ])
        .await;

        let of = |kind: &str| {
            sent.iter()
                .filter(|m| m["type"] == kind)
                .collect::<Vec<_>>()
        };
        let inits = of("monitor:dag_init");
        let updates = of("monitor:task_update");
        for root in ["root-A", "root-B"] {
            assert!(
                inits
                    .iter()
                    .chain(&updates)
                    .any(|m| m["payload"]["rootId"] == root)
            );
        }
        // Each root replayed its dag_init + its task_update — nothing clobbered.
        assert_eq!(inits.len(), 2);
        assert_eq!(updates.len(), 2);
    })
    .unwrap();
}

#[test]
fn does_not_buffer_when_the_frame_is_delivered_to_a_live_socket() {
    sb_rt::run(async {
        let portal = portal();
        let (ws, chat_id, _) = open(&portal).await;

        markdown(&portal.channel, &chat_id, "Live answer.").await;
        ws.sync().await;

        assert!(
            ws.of_type("markdown")
                .iter()
                .any(|m| m["text"] == "Live answer.")
        );
        assert!(portal.channel.test_pending_delivery(&chat_id).is_none());
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn does_not_buffer_transient_frames_typing_for_an_offline_chat() {
    sb_rt::run(async {
        let (channel, _dir) = Setup::default().build();
        channel.send_typing_indicator("ghost-chat").await.unwrap();
        assert!(channel.test_pending_delivery("ghost-chat").is_none());
        channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn bounds_the_per_chat_buffer_evicting_oldest_frames_beyond_the_cap() {
    sb_rt::run(async {
        let (channel, _dir) = Setup::default().build();
        let cap = WebChannel::test_max_pending_delivery_frames();
        for i in 0..cap + 5 {
            markdown(&channel, "ghost-chat", &format!("answer {i}")).await;
        }

        let frames = buffered(&channel, "ghost-chat");
        assert_eq!(frames.len(), cap);
        // Oldest evicted: the surviving window is the LAST `cap` frames.
        assert_eq!(frames[0]["text"], "answer 5");
        assert_eq!(frames[cap - 1]["text"], format!("answer {}", cap + 4));
        channel.disconnect().await.unwrap();
    })
    .unwrap();
}

// ─── verify:gate_decision enforcement ────────────────────────────────────────

/// Sends a gate decision from an identified socket that owns `task-1`; returns the ack and
/// what the bus was given. `bus`: the emitter's answer, or `None` for no emitter.
async fn gate(bus: Option<Option<bool>>, extra: Value) -> (Value, Emitted) {
    let portal = portal();
    let emitted = bus.map(|reply| emitter(&portal.channel, reply));
    let (ws, chat_id) = identified(&portal).await;
    owner_resolver(&portal.channel, Some("task-1"), chat_id);
    let mut frame =
        json!({ "type": "verify:gate_decision", "taskId": "task-1", "verdict": "approve" });
    frame
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    ws.send(&frame);
    let ack = ws.wait_type("verify:gate_ack").await;
    (ack, emitted.unwrap_or_default())
}

fn assert_ack(ack: &Value, accepted: bool, verdict: Option<&str>, enforced: bool) {
    assert_eq!(ack["accepted"], accepted);
    if let Some(verdict) = verdict {
        assert_eq!(ack["supervisorVerdict"], verdict);
    }
    assert_eq!(ack["enforced"], enforced);
}

#[test]
fn forwards_an_owned_gate_decision_onto_the_workspace_bus_and_acks_it_as_enforced() {
    sb_rt::run(async {
        // The emitter reports that a consumer actually received the verdict.
        let (ack, emitted) = gate(Some(Some(true)), json!({ "note": "looks good" })).await;
        let emitted = emitted.borrow();
        assert_eq!(emitted[0].0, "verify:gate_decision");
        assert_eq!(emitted[0].1["taskId"], "task-1");
        assert_eq!(emitted[0].1["verdict"], "approve");
        assert_eq!(emitted[0].1["note"], "looks good");
        assert_ack(&ack, true, Some("approve"), true);
    })
    .unwrap();
}

#[test]
fn does_not_ack_an_approve_as_enforced_when_the_bus_has_an_emitter_but_no_consumer() {
    sb_rt::run(async {
        let (ack, emitted) = gate(Some(Some(false)), json!({})).await;
        assert_eq!(emitted.borrow().len(), 1);
        assert_ack(&ack, false, Some("approve"), false);
    })
    .unwrap();
}

#[test]
fn treats_an_emitter_that_does_not_report_consumer_delivery_as_not_enforced() {
    sb_rt::run(async {
        let (ack, _) = gate(Some(None), json!({})).await;
        assert_ack(&ack, false, None, false);
    })
    .unwrap();
}

#[test]
fn does_not_ack_an_approve_as_accepted_when_no_bus_consumer_is_wired_not_yet_enforced() {
    sb_rt::run(async {
        let (ack, _) = gate(None, json!({})).await;
        assert_ack(&ack, false, Some("approve"), false);
    })
    .unwrap();
}

// ─── attachment data validation ──────────────────────────────────────────────

#[test]
fn rejects_an_attachment_that_declares_mimetype_name_but_carries_no_data_no_raw_size_trust() {
    sb_rt::run(async {
        let portal = portal();
        let routed = handler(&portal.channel);
        let (ws, _, _) = open(&portal).await;

        act(
            &ws,
            json!({
                "type": "message",
                "clientMessageId": "client-msg-nodata",
                "text": "(voice message)",
                // No `data` field; a tiny claimed size used to slip past validation.
                "attachments": [{ "name": "fake.png", "type": "image/png", "size": 1 }],
            }),
        )
        .await;

        assert!(routed.borrow().is_empty());
        let reason = r#"File "fake.png" was rejected: unsupported format or invalid content."#;
        assert!(texts(&ws).contains(&reason.to_owned()), "{:?}", texts(&ws));
    })
    .unwrap();
}

// ─── rate-limit cleanup (L8) ─────────────────────────────────────────────────

#[test]
fn runs_per_chat_cleanup_no_per_stream_state_leak_when_a_rate_limited_client_closes() {
    sb_rt::run(async {
        let portal = portal();
        let (ws, chat_id, _) = open(&portal).await;
        // Per-chat state the disconnect cleanup must drop.
        let stream_id = portal
            .channel
            .start_streaming_message(&chat_id)
            .await
            .unwrap()
            .unwrap();

        // WS_RATE_LIMIT is 20; the 21st message trips the limit → ws.close(1008).
        for _ in 0..21 {
            ws.send(&json!({ "type": "ping" }));
        }
        assert_eq!(
            ws.wait_close().await,
            (1008, "Rate limit exceeded".to_owned())
        );

        // The close event arrives after the rate-limit branch returned.
        until("the disconnect", || {
            !portal.channel.test_has_client(&chat_id)
        })
        .await;
        assert!(!portal.channel.test_has_stream(&stream_id));
    })
    .unwrap();
}

// ─── response attribution (LRN-20b) ──────────────────────────────────────────

type Reaction = (ReactionType, ReactionTarget, Option<String>, ReactionSource);

#[derive(Default)]
struct Port {
    recorded: RefCell<Vec<(String, String, ResponseAttribution)>>,
    reactions: RefCell<Vec<Reaction>>,
}

impl ResponseFeedbackPort for Port {
    fn record_response(&self, chat_id: &str, message_ref: &str, attribution: ResponseAttribution) {
        self.recorded
            .borrow_mut()
            .push((chat_id.to_owned(), message_ref.to_owned(), attribution));
    }

    fn react(
        &self,
        r#type: ReactionType,
        target: ReactionTarget,
        user_id: Option<&str>,
        source: ReactionSource,
    ) -> bool {
        let user = user_id.map(str::to_owned);
        self.reactions
            .borrow_mut()
            .push((r#type, target, user, source));
        true
    }
}

async fn attributing() -> (TestPortal, Ws, String, Rc<Port>) {
    let portal = portal();
    let (ws, chat_id, _) = open(&portal).await;
    let port = Rc::new(Port::default());
    portal.channel.set_feedback_handler(Some(port.clone()));
    (portal, ws, chat_id, port)
}

#[test]
fn records_a_final_response_under_the_messageid_the_client_receives_and_a_plain_send_not_at_all() {
    sb_rt::run(async {
        let (portal, ws, chat_id, port) = attributing().await;
        let attribution = ResponseAttribution {
            instinct_ids: vec!["instinct-a".to_owned()],
            warned_rules: Vec::new(),
            run_id: Some("run-1".to_owned()),
            requester_user_id: Some("u1".to_owned()),
        };
        let options = SendMarkdownOptions {
            response_attribution: Some(attribution.clone()),
        };
        portal
            .channel
            .send_markdown(&chat_id, &"the answer".into(), Some(options))
            .await
            .unwrap();
        markdown(&portal.channel, &chat_id, "a notice").await;
        ws.sync().await;

        let frame = ws
            .of_type("markdown")
            .into_iter()
            .find(|f| f["text"] == "the answer")
            .unwrap();
        let message_id = frame["messageId"].as_str().unwrap().to_owned();
        assert!(frame.get("instinctIds").is_none());
        assert_eq!(
            *port.recorded.borrow(),
            [(chat_id, message_id, attribution)]
        );
    })
    .unwrap();
}

#[test]
fn attributes_a_feedback_button_through_the_message_it_names_ignoring_client_instinct_ids() {
    sb_rt::run(async {
        let (_portal, ws, chat_id, port) = attributing().await;

        ws.send_and_sync(&json!({
            "type": "feedback",
            "feedbackType": "thumbs_down",
            "messageId": "msg-7",
            "instinctIds": ["forged"],
        }))
        .await;
        {
            let reactions = port.reactions.borrow();
            assert_eq!(reactions.len(), 1);
            let (kind, target, user, source) = &reactions[0];
            assert_eq!(*kind, ReactionType::ThumbsDown);
            assert_eq!(target.chat_id, chat_id);
            assert_eq!(target.message_ref.as_deref(), Some("msg-7"));
            assert_eq!(user.as_deref(), Some(chat_id.as_str()));
            assert_eq!(*source, ReactionSource::Button);
        }

        // A frame that names no message teaches nothing (an old client's shape).
        ws.send_and_sync(&json!({
            "type": "feedback",
            "feedbackType": "thumbs_up",
            "instinctIds": ["forged"],
        }))
        .await;
        assert_eq!(port.reactions.borrow().len(), 1);
    })
    .unwrap();
}

// ─── shutdown teardown ───────────────────────────────────────────────────────

#[test]
fn does_not_repopulate_recentlydisconnected_when_an_async_ws_close_fires_after_disconnect() {
    sb_rt::run(async {
        let portal = portal();
        let (ws, _, _) = open(&portal).await;

        portal.channel.disconnect().await.unwrap();

        // The close event arrives after disconnect() cleared the maps.
        ws.wait_close().await;
        until("the end of the socket", || ws.ended()).await;
        sb_rt::sleep(50.0).await;
        assert_eq!(portal.channel.test_recently_disconnected(), 0);
    })
    .unwrap();
}
