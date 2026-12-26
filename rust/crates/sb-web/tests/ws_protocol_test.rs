//! `src/channels/web/ws-protocol.test.ts`.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use common::web::{Setup, Ws};
use sb_contracts::channels::channel_core_interface::IChannelCore;
use sb_web::channels::web::channel::WebChannelOptions;
use sb_web::channels::web::ws_protocol::WS_CHAT_PATH;
use serde_json::json;

#[test]
fn accepts_the_chat_socket_on_the_portals_path_and_answers_session_init() {
    sb_rt::run(async {
        let (channel, _dir) = Setup {
            port: 0.0,
            options: WebChannelOptions {
                allowed_hosts: Some(Vec::new()),
                trusted_origins: Some(Vec::new()),
                ..Default::default()
            },
            ..Default::default()
        }
        .build();
        channel.connect().await.unwrap();
        let ws = Ws::connect(channel.bound_port(), WS_CHAT_PATH, &[])
            .await
            .expect("handshake refused");
        ws.send(&json!({ "type": "session_init" }));
        let first = ws.wait_type("connected").await;
        assert_eq!(first["type"], "connected");
        assert!(first["chatId"].is_string());
        ws.destroy();
        channel.disconnect().await.unwrap();
    })
    .unwrap();
}
