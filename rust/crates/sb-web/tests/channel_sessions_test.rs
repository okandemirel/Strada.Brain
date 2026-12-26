//! `channel.test.ts`: reconnect security, post-setup bootstrap and the monitor profile boundary.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::rc::Rc;

use common::web::{Setup, TestPortal, Ws, close_socket, connect_profile, handshake, until};
use sb_contracts::channels::channel_core_interface::IChannelCore;
use sb_contracts::channels::channel_core_interface::IChannelSender;
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::{AppError, LocalFuture};
use sb_web::channels::web::channel::WebChannel;
use serde_json::{Value, json};

const WELCOME: &str = "Hi, I'm Strada. What should I call you?";
const A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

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

// ─── reconnect security ──────────────────────────────────────────────────────

#[test]
fn does_not_let_an_unauthenticated_legacy_request_take_over_an_existing_profile() {
    sb_rt::run(async {
        let (channel, _dir) = Setup::default().build();
        let store = channel.test_identity_store();
        let victim = store.issue(None).unwrap();

        let data =
            sb_js::json::parse(&json!({ "legacyProfileChatId": victim.profile_id }).to_string())
                .unwrap();
        let result = channel.test_resolve_web_identity(&data).unwrap().unwrap();

        // Attacker gets a fresh identity, not the victim's profile…
        assert_ne!(result.profile_id, victim.profile_id);
        // …and the victim's original token still verifies (was not overwritten).
        assert!(
            store
                .verify(&victim.profile_id, &victim.profile_token)
                .unwrap()
        );
    })
    .unwrap();
}

#[test]
fn requires_the_reconnect_token_to_reclaim_a_recently_disconnected_chatid() {
    sb_rt::run(async {
        let portal = portal();
        let (first, chat_id, token) = open(&portal).await;
        close_socket(&portal.channel, &first, &chat_id).await;

        let (second, _, _) = open(&portal).await;
        second
            .send_and_sync(
                &json!({ "type": "reconnect", "chatId": chat_id, "reconnectToken": token }),
            )
            .await;

        let sent = second.messages();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1]["chatId"], chat_id.as_str());
        assert_ne!(sent[1]["reconnectToken"], token.as_str());
    })
    .unwrap();
}

#[test]
fn rejects_reconnect_attempts_with_the_wrong_token_even_if_the_chatid_is_known() {
    sb_rt::run(async {
        let portal = portal();
        let (first, chat_id, _) = open(&portal).await;
        close_socket(&portal.channel, &first, &chat_id).await;

        let (second, _, _) = open(&portal).await;
        second
            .send_and_sync(
                &json!({ "type": "reconnect", "chatId": chat_id, "reconnectToken": "wrong-token" }),
            )
            .await;

        let sent = second.messages();
        assert_eq!(sent.len(), 2);
        assert_ne!(sent[1]["chatId"], chat_id.as_str());
    })
    .unwrap();
}

#[test]
fn reclaims_the_live_session_during_a_refresh_race_when_the_active_token_matches() {
    sb_rt::run(async {
        let portal = portal();
        let (first, chat_id, token) = open(&portal).await;
        let (second, _, _) = open(&portal).await;

        second
            .send_and_sync(
                &json!({ "type": "reconnect", "chatId": chat_id, "reconnectToken": token }),
            )
            .await;

        let sent = second.messages();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1]["chatId"], chat_id.as_str());
        assert_ne!(sent[1]["reconnectToken"], token.as_str());
        // WEB-1: the displaced socket gets the dedicated "session taken" code (was 1000),
        // which tells the portal not to auto-reconnect and take the chat straight back.
        assert_eq!(first.wait_close().await, (4001, "session_taken".to_owned()));
    })
    .unwrap();
}

// ─── post-setup bootstrap ────────────────────────────────────────────────────

fn greet(channel: &WebChannel) {
    let sender = channel.clone();
    channel.set_post_setup_bootstrap_handler(Some(Rc::new(move |context| {
        let sender = sender.clone();
        let sent: LocalFuture<'static, Result<(), AppError>> = Box::pin(async move {
            sender
                .send_text(&context.chat_id, &WELCOME.into())
                .await
                .map(drop)
        });
        sent
    })));
}

fn welcomes(ws: &Ws) -> usize {
    ws.of_type("text")
        .iter()
        .filter(|message| message["text"] == WELCOME)
        .count()
}

#[test]
fn waits_for_the_resolved_session_before_emitting_the_post_setup_welcome() {
    sb_rt::run(async {
        let portal = portal();
        greet(&portal.channel);
        let (socket, _, _) = open(&portal).await;
        socket.sync().await;
        assert_eq!(socket.of_type("text").len(), 0);

        handshake(&socket, &json!({ "type": "session_init" })).await;
        until("the welcome", || welcomes(&socket) > 0).await;
        socket.sync().await;
        assert_eq!(welcomes(&socket), 1);
    })
    .unwrap();
}

#[test]
fn emits_exactly_one_strada_welcome_across_duplicate_session_init_handshakes() {
    sb_rt::run(async {
        let portal = portal();
        greet(&portal.channel);
        let (first, _, _) = open(&portal).await;
        handshake(&first, &json!({ "type": "session_init" })).await;
        let (second, _, _) = open(&portal).await;
        handshake(&second, &json!({ "type": "session_init" })).await;

        until("a welcome", || welcomes(&first) + welcomes(&second) > 0).await;
        sb_rt::sleep(50.0).await;
        first.sync().await;
        second.sync().await;
        assert_eq!(welcomes(&first) + welcomes(&second), 1);
    })
    .unwrap();
}

// ─── monitor profile boundary (13F5 / 4.7) ───────────────────────────────────

fn frame(kind: &str, payload: Value, origin: Option<&str>) -> String {
    let mut frame = json!({ "type": kind, "payload": payload, "timestamp": 1 });
    if let Some(origin) = origin {
        frame["origin"] = origin.into();
    }
    frame.to_string()
}

#[test]
fn does_not_deliver_one_profiles_monitor_frame_to_another_profiles_socket() {
    sb_rt::run(async {
        let portal = portal();
        let alice = connect_profile(&portal.channel, portal.port, Some(A)).await;
        let bob = connect_profile(&portal.channel, portal.port, Some(B)).await;

        let nodes = json!([{ "id": "n1", "task": "alice's secret request" }]);
        portal.channel.broadcast_raw(&frame(
            "monitor:dag_init",
            json!({ "rootId": "ep-A", "nodes": nodes }),
            Some(A),
        ));
        alice.ws.sync().await;
        bob.ws.sync().await;

        assert_eq!(alice.ws.of_type("monitor:dag_init").len(), 1);
        assert_eq!(bob.ws.of_type("monitor:dag_init").len(), 0);

        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

/// Alice's board of one finished node.
fn board(channel: &WebChannel) {
    channel.broadcast_raw(&frame(
        "monitor:dag_init",
        json!({ "rootId": "ep-A", "nodes": [{ "id": "n1" }] }),
        Some(A),
    ));
    channel.broadcast_raw(&frame(
        "monitor:task_update",
        json!({ "rootId": "ep-A", "nodeId": "n1", "status": "completed" }),
        Some(A),
    ));
}

#[test]
fn does_not_replay_another_profiles_retained_board_on_reconnect() {
    sb_rt::run(async {
        let portal = portal();
        let alice = connect_profile(&portal.channel, portal.port, Some(A)).await;
        board(&portal.channel);
        close_socket(&portal.channel, &alice.ws, &alice.chat_id).await;

        // A DIFFERENT profile connects fresh — it must not inherit alice's board.
        let bob = connect_profile(&portal.channel, portal.port, Some(B)).await;
        assert_eq!(bob.ws.of_type("monitor:dag_init").len(), 0);
        assert_eq!(bob.ws.of_type("monitor:task_update").len(), 0);

        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn replays_the_profiles_own_retained_board_on_reconnect() {
    sb_rt::run(async {
        let portal = portal();
        let alice = connect_profile(&portal.channel, portal.port, Some(A)).await;
        board(&portal.channel);
        close_socket(&portal.channel, &alice.ws, &alice.chat_id).await;

        let again = connect_profile(&portal.channel, portal.port, Some(A)).await;
        assert_eq!(again.ws.of_type("monitor:dag_init").len(), 1);
        assert_eq!(again.ws.of_type("monitor:task_update").len(), 1);

        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn still_broadcasts_a_frame_that_carries_no_origin_to_every_profile() {
    sb_rt::run(async {
        let portal = portal();
        let alice = connect_profile(&portal.channel, portal.port, Some(A)).await;
        let bob = connect_profile(&portal.channel, portal.port, Some(B)).await;

        portal
            .channel
            .broadcast_raw(&frame("canvas:shapes_add", json!({ "shapes": [] }), None));
        portal
            .channel
            .broadcast_raw(&frame("budget:warning", json!({ "pct": 80 }), None));

        for (name, client) in [("alice", &alice), ("bob", &bob)] {
            client.ws.sync().await;
            assert_eq!(client.ws.of_type("canvas:shapes_add").len(), 1, "{name}");
            assert_eq!(client.ws.of_type("budget:warning").len(), 1, "{name}");
        }

        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn still_shows_another_channels_activity_an_origin_that_is_not_a_web_profile() {
    sb_rt::run(async {
        let portal = portal();
        let alice = connect_profile(&portal.channel, portal.port, Some(A)).await;
        let bob = connect_profile(&portal.channel, portal.port, Some(B)).await;

        // A Telegram conversation scope: never issued by this channel's identity store.
        portal.channel.broadcast_raw(&frame(
            "monitor:dag_init",
            json!({ "rootId": "ep-T", "nodes": [] }),
            Some("telegram-chat-4711"),
        ));
        alice.ws.sync().await;
        bob.ws.sync().await;

        assert_eq!(alice.ws.of_type("monitor:dag_init").len(), 1);
        assert_eq!(bob.ws.of_type("monitor:dag_init").len(), 1);

        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}
