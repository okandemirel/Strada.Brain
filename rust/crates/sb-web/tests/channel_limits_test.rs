//! `channel.test.ts`: streamed updates, attachment limits, `dag_init` replay, non-Latin-1 names
//! and identity growth.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::rc::Rc;

use common::web::{
    Session, Setup, TestPortal, Ws, close_socket, get, handshake, session_with, until,
};
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelRichMessaging, IChannelStreaming,
};
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_net::utils::media_processor::{
    MAX_AUDIO_SIZE, MAX_DOCUMENT_SIZE, MAX_IMAGE_SIZE, MAX_VIDEO_SIZE,
};
use sb_web::channels::web::channel::WebChannel;
use sb_web::channels::web::ws_protocol::{
    MAX_ATTACHMENT_BYTES_PER_MESSAGE, WS_MAX_PAYLOAD_BYTES, apply_stream_update, media_size_limits,
};
use serde_json::{Value, json};

fn portal() -> TestPortal {
    TestPortal::new(Setup::default())
}

fn ignore_messages(channel: &WebChannel) {
    channel.on_message(Rc::new(|_| {
        let done: LocalFuture<'static, Result<(), AppError>> = Box::pin(async { Ok(()) });
        done
    }));
}

/// A new socket, the chat it was given and its reconnect token.
async fn connect_client(portal: &TestPortal) -> (Ws, String, String) {
    let ws = Ws::open(portal.port).await;
    let connected = ws.wait_type("connected").await;
    let text = |key: &str| connected[key].as_str().unwrap().to_owned();
    let (chat_id, token) = (text("chatId"), text("reconnectToken"));
    (ws, chat_id, token)
}

// ─── streamed updates: replace vs append (WEB-2) ─────────────────────────────

/// One frame folded into what the portal shows, the way it applies it.
fn applied(current: &str, frame: &Value) -> String {
    let frame = sb_js::json::parse(&frame.to_string()).unwrap();
    apply_stream_update(&JsString::from(current), &frame).to_string_lossy()
}

fn client_text(ws: &Ws, stream_id: &str) -> String {
    ws.of_type("stream_update")
        .iter()
        .filter(|frame| frame["streamId"] == stream_id)
        .fold(String::new(), |text, frame| applied(&text, frame))
}

async fn start_stream(channel: &WebChannel, chat_id: &str) -> String {
    channel
        .start_streaming_message(chat_id)
        .await
        .unwrap()
        .unwrap()
}

async fn update(channel: &WebChannel, chat_id: &str, stream_id: &str, text: &str) {
    channel
        .update_streaming_message(chat_id, stream_id, &text.into())
        .await
        .unwrap();
}

#[test]
fn shows_each_replacement_status_line_exactly_longer_or_shorter() {
    sb_rt::run(async {
        let portal = portal();
        let channel = &portal.channel;
        let (ws, chat_id, _) = connect_client(&portal).await;
        let stream_id = start_stream(channel, &chat_id).await;

        for line in [
            "Aşama: çalışma. Dosyaları inceleyip bulduklarımı paylaşacağım.",
            "Aşama: düzenleme. Değişiklikleri uygulayıp testlerle doğrulayacağım, sonra raporlayacağım.",
            "Aşama: bitti.",
        ] {
            update(channel, &chat_id, &stream_id, line).await;
            ws.sync().await;
            assert_eq!(client_text(&ws, &stream_id), line);
        }
    })
    .unwrap();
}

#[test]
fn still_sends_an_appending_stream_as_deltas_guard() {
    sb_rt::run(async {
        let portal = portal();
        let channel = &portal.channel;
        let (ws, chat_id, _) = connect_client(&portal).await;
        let stream_id = start_stream(channel, &chat_id).await;

        for text in ["Hello", "Hello world", "Hello world"] {
            update(channel, &chat_id, &stream_id, text).await;
        }
        ws.sync().await;

        let updates = ws.of_type("stream_update");
        let deltas: Vec<&Value> = updates.iter().map(|m| &m["delta"]).collect();
        assert_eq!(deltas, ["Hello", " world"]);
        assert!(updates.iter().all(|m| m.get("text").is_none()));
    })
    .unwrap();
}

#[test]
fn sends_the_whole_text_after_the_client_was_away_instead_of_a_delta_it_cannot_apply() {
    sb_rt::run(async {
        let portal = portal();
        let channel = &portal.channel;
        let (first, chat_id, token) = connect_client(&portal).await;
        let stream_id = start_stream(channel, &chat_id).await;
        update(channel, &chat_id, &stream_id, "Step 1").await;

        close_socket(channel, &first, &chat_id).await;
        // Produced while nobody is connected: stream frames are not buffered.
        update(channel, &chat_id, &stream_id, "Step 1, step 2").await;

        let reconnect = json!({ "type": "reconnect", "chatId": chat_id, "reconnectToken": token });
        let second = session_with(portal.port, &reconnect).await.ws;
        update(channel, &chat_id, &stream_id, "Step 1, step 2, step 3").await;
        second.sync().await;

        // The reconnected client kept "Step 1" from before; the update replaces it.
        let frame = second.of_type("stream_update").remove(0);
        assert_eq!(applied("Step 1", &frame), "Step 1, step 2, step 3");
    })
    .unwrap();
}

// ─── attachment limits shared with the portal (WEB-3) ────────────────────────

#[test]
fn keeps_the_portals_per_type_caps_equal_to_the_servers_media_gate_drift_guard() {
    assert_eq!(
        [
            media_size_limits::IMAGE as f64,
            media_size_limits::VIDEO as f64,
            media_size_limits::AUDIO as f64,
            media_size_limits::DOCUMENT as f64,
        ],
        [
            MAX_IMAGE_SIZE,
            MAX_VIDEO_SIZE,
            MAX_AUDIO_SIZE,
            MAX_DOCUMENT_SIZE
        ]
    );
}

#[test]
fn fits_a_messages_whole_attachment_budget_base64_encoded_in_one_frame() {
    let encoded = MAX_ATTACHMENT_BYTES_PER_MESSAGE.div_ceil(3) * 4;
    assert!(encoded < WS_MAX_PAYLOAD_BYTES);
    // Leaves at least a megabyte for the text and the JSON around it.
    assert!(WS_MAX_PAYLOAD_BYTES - encoded >= 1024 * 1024);
}

#[test]
fn names_the_size_limit_a_too_large_document_hit() {
    sb_rt::run(async {
        let portal = portal();
        ignore_messages(&portal.channel);
        let ws = Ws::open(portal.port).await;

        // 12 MiB of spaces behind "%PDF-1.7", base64: "JVBERi0xLjcg" is its first 9 bytes.
        let rest = 12 * 1024 * 1024 - 9;
        assert_eq!(rest % 3, 0);
        let data = format!("JVBERi0xLjcg{}", "ICAg".repeat(rest / 3));
        ws.send(&json!({
            "type": "message",
            "clientMessageId": "client-msg-big-pdf",
            "text": "spec",
            "attachments": [{ "name": "spec.pdf", "type": "application/pdf", "data": data }],
        }));

        let expected = r#"File "spec.pdf" was rejected: File size 12MB exceeds 10MB limit."#;
        until("the refusal", || {
            ws.of_type("text").iter().any(|m| m["text"] == expected)
        })
        .await;
    })
    .unwrap();
}

// ─── monitor replay: dag_init adds to a board (WEB-6) ────────────────────────

fn frame(kind: &str, payload: Value) -> String {
    json!({ "type": kind, "payload": payload, "timestamp": 1 }).to_string()
}

async fn replay_after_reconnect(portal: &TestPortal, feed: impl FnOnce()) -> Vec<Value> {
    let (first, chat_id, token) = connect_client(portal).await;
    feed();
    first.sync().await;
    close_socket(&portal.channel, &first, &chat_id).await;
    let init = json!({ "type": "session_init", "chatId": chat_id, "reconnectToken": token });
    let second = session_with(portal.port, &init).await.ws;
    second
        .messages()
        .into_iter()
        .filter(|m| m["type"].as_str().unwrap().starts_with("monitor:"))
        .collect()
}

fn types(frames: &[Value]) -> Vec<&str> {
    frames.iter().map(|m| m["type"].as_str().unwrap()).collect()
}

#[test]
fn replays_every_card_of_a_root_and_the_updates_of_the_earlier_ones() {
    sb_rt::run(async {
        let portal = portal();
        let channel = &portal.channel;
        let replayed = replay_after_reconnect(&portal, || {
            channel.broadcast_raw(&frame(
                "monitor:dag_init",
                json!({
                    "rootId": "ep-1",
                    "nodes": [{ "id": "g1" }, { "id": "g2" }],
                    "edges": [{ "source": "g1", "target": "g2" }],
                }),
            ));
            channel.broadcast_raw(&frame(
                "monitor:task_update",
                json!({ "rootId": "ep-1", "nodeId": "g1", "status": "completed" }),
            ));
            channel.broadcast_raw(&frame(
                "monitor:dag_init",
                json!({
                    "rootId": "ep-1",
                    "nodes": [{ "id": "req-worker", "status": "executing" }],
                    "edges": [],
                }),
            ));
        })
        .await;

        let dag_inits: Vec<&Value> = replayed
            .iter()
            .filter(|m| m["type"] == "monitor:dag_init")
            .collect();
        assert_eq!(dag_inits.len(), 1);
        let payload = &dag_inits[0]["payload"];
        let ids: Vec<&str> = payload["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["g1", "g2", "req-worker"]);
        assert_eq!(
            payload["edges"],
            json!([{ "source": "g1", "target": "g2" }])
        );
        assert_eq!(
            types(&replayed),
            ["monitor:dag_init", "monitor:task_update"]
        );
        channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn still_lets_a_restructure_reset_the_roots_board_guard() {
    sb_rt::run(async {
        let portal = portal();
        let channel = &portal.channel;
        let replayed = replay_after_reconnect(&portal, || {
            channel.broadcast_raw(&frame(
                "monitor:dag_init",
                json!({ "rootId": "ep-2", "nodes": [{ "id": "a" }, { "id": "b" }], "edges": [] }),
            ));
            channel.broadcast_raw(&frame(
                "monitor:task_update",
                json!({ "rootId": "ep-2", "nodeId": "a", "status": "completed" }),
            ));
            channel.broadcast_raw(&frame(
                "monitor:dag_restructure",
                json!({ "rootId": "ep-2", "nodes": [{ "id": "a" }], "edges": [] }),
            ));
        })
        .await;

        assert_eq!(types(&replayed), ["monitor:dag_restructure"]);
        channel.disconnect().await.unwrap();
    })
    .unwrap();
}

// ─── attachment downloads with non-Latin-1 names (CHN-15) ────────────────────

/// The status and `Content-Disposition` of the download of a file delivered as `name`.
async fn download(name: &str, mime_type: &str) -> (u16, String) {
    let portal = portal();
    let data = b"\x89PNG\r\n\x1a\n".to_vec();
    let attachment = Attachment {
        r#type: AttachmentType::File,
        name: name.to_owned().into(),
        url: None,
        size: Some(data.len() as f64),
        data: Some(data),
        mime_type: Some(mime_type.to_owned()),
    };
    // No socket holds "chat-1": the frame is read off the buffer, where the original
    // replaces `sendToClient`.
    portal
        .channel
        .send_attachment("chat-1", attachment)
        .await
        .unwrap();
    let frames = portal.channel.test_pending_delivery("chat-1").unwrap();
    let sent: Value = serde_json::from_str(&frames[0]).unwrap();
    let out = get(portal.port, sent["href"].as_str().unwrap(), &[]).await;
    portal.channel.disconnect().await.unwrap();
    let disposition = out.header("content-disposition").unwrap().to_owned();
    (out.status, disposition)
}

#[test]
fn serves_a_turkish_file_name_with_an_ascii_fallback_and_the_exact_utf_8_name() {
    sb_rt::run(async {
        let (status, disposition) = download("Ekran_ş.png", "image/png").await;
        assert_eq!(status, 200);
        assert_eq!(
            disposition,
            "inline; filename=\"Ekran_s.png\"; filename*=UTF-8''Ekran_%C5%9F.png"
        );
    })
    .unwrap();
}

#[test]
fn serves_an_emoji_file_name() {
    sb_rt::run(async {
        let (status, disposition) = download("rapor 📊.pdf", "application/pdf").await;
        assert_eq!(status, 200);
        assert!(
            disposition.starts_with("attachment; filename=\"rapor _"),
            "{disposition}"
        );
        assert!(disposition.contains("filename*=UTF-8''rapor%20%F0%9F%93%8A.pdf"));
    })
    .unwrap();
}

// ─── web identity growth (CHN-19) ────────────────────────────────────────────

/// A socket from the address of `port`, after its `session_init` was answered or refused.
async fn connect_from(port: u16, mut init: Value) -> (Ws, Value) {
    let ws = Ws::open(port).await;
    ws.wait_type("connected").await;
    init["type"] = "session_init".into();
    let connected = handshake(&ws, &init).await;
    (ws, connected)
}

#[test]
fn limits_how_many_new_identities_one_address_is_issued_never_a_returning_one() {
    sb_rt::run(async {
        let portal = portal();
        let channel = &portal.channel;
        let here = channel.test_listener_from("10.0.0.7");
        let there = channel.test_listener_from("10.0.0.8");
        let identities = || channel.test_identity_store().count().unwrap();

        let (_first_ws, first) = connect_from(here.port(), json!({})).await;
        let returning = json!({
            "profileId": first["profileId"],
            "profileToken": first["profileToken"],
        });
        for _ in 1..20 {
            connect_from(here.port(), json!({})).await;
        }
        assert_eq!(identities(), 20.0);

        let refused = Ws::open(here.port()).await;
        refused.wait_type("connected").await;
        refused.send(&json!({ "type": "session_init" }));
        let close = refused.wait_close().await;
        assert_eq!(close.0, 1008);
        assert!(
            refused
                .of_type("connected")
                .iter()
                .all(|m| m.get("profileId").is_none())
        );
        assert_eq!(identities(), 20.0);

        // Another address is counted on its own, and a browser that holds an identity
        // verifies it whatever its address has been issued.
        let (_other_ws, other) = connect_from(there.port(), json!({})).await;
        assert!(other["profileId"].is_string());
        let (_back_ws, back) = connect_from(here.port(), returning).await;
        assert_eq!(back["profileId"], first["profileId"]);
        channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn marks_an_identity_that_sends_a_message_so_it_is_never_pruned_as_abandoned() {
    sb_rt::run(async {
        let portal = portal();
        let channel = &portal.channel;
        ignore_messages(channel);
        let init = json!({ "type": "session_init" });
        let _owner: Session = session_with(portal.port, &init).await; // never pruned
        let talker = session_with(portal.port, &init).await;
        let idle = session_with(portal.port, &init).await;
        talker
            .ws
            .send_and_sync(&json!({ "type": "message", "text": "build the level" }))
            .await;
        sb_rt::sleep(20.0).await;

        let store = channel.test_identity_store();
        let id = |session: &Session| session.connected["profileId"].as_str().unwrap().to_owned();
        let token = |session: &Session| {
            session.connected["profileToken"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let in_a_year = sb_rt::date_now() + 365.0 * 24.0 * 60.0 * 60.0 * 1000.0;
        assert_eq!(store.prune_abandoned(Some(in_a_year)).unwrap(), 1.0);
        assert!(store.verify(&id(&talker), &token(&talker)).unwrap());
        assert!(!store.verify(&id(&idle), &token(&idle)).unwrap());
        // Pruned, but still an identity this instance issued: its traffic stays private to
        // it, and the instance stays shared.
        assert!(store.has(&id(&idle)).unwrap());
        assert_eq!(store.count().unwrap(), 3.0);
        assert!(!channel.test_monitor_frame_visible(&id(&idle), &id(&talker)));
        assert!(channel.test_instance_shared());
        channel.disconnect().await.unwrap();
    })
    .unwrap();
}
