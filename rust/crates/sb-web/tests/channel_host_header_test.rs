//! `src/channels/web/channel.host-header.test.ts`.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use common::TempDir;
use common::web::{Dashboard, Setup, Ws, get};
use sb_contracts::channels::channel_core_interface::IChannelCore;
use sb_web::channels::web::channel::{WebChannel, WebChannelOptions};

fn options(allowed: &[&str], trusted: &[&str]) -> WebChannelOptions {
    let owned = |list: &[&str]| Some(list.iter().map(|v| (*v).to_owned()).collect());
    WebChannelOptions {
        dashboard_auth_token: Some("dash-secret".to_owned()),
        allowed_hosts: owned(allowed),
        trusted_origins: owned(trusted),
        ..Default::default()
    }
}

async fn started(dashboard: &Dashboard, options: WebChannelOptions) -> (WebChannel, u16, TempDir) {
    let (channel, dir) = Setup {
        port: 0.0,
        dashboard_port: f64::from(dashboard.port()),
        options,
        ..Default::default()
    }
    .build();
    channel.connect().await.unwrap();
    let port = channel.bound_port();
    (channel, port, dir)
}

#[test]
fn refuses_a_foreign_host_before_the_proxy_the_dashboard_token_is_never_used() {
    sb_rt::run(async {
        let dashboard = Dashboard::ok().await;
        let (channel, port, _dir) = started(&dashboard, options(&[], &[])).await;

        let host = format!("evil.test:{port}");
        let reply = get(port, "/api/config", &[("host", &host)]).await;

        assert_eq!(reply.status, 403);
        assert!(reply.text().contains("HTTP_ALLOWED_HOSTS"));
        assert!(dashboard.requests().is_empty());
        channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn refuses_a_foreign_host_on_the_static_routes_too() {
    sb_rt::run(async {
        let dashboard = Dashboard::ok().await;
        let (channel, port, _dir) = started(&dashboard, options(&[], &[])).await;
        let host = format!("evil.test:{port}");
        assert_eq!(get(port, "/", &[("host", &host)]).await.status, 403);
        assert_eq!(get(port, "/health", &[("host", &host)]).await.status, 403);
        channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn still_proxies_the_portals_own_loopback_request_token_included() {
    sb_rt::run(async {
        let dashboard = Dashboard::ok().await;
        let (channel, port, _dir) = started(&dashboard, options(&[], &[])).await;

        for host in [format!("localhost:{port}"), format!("127.0.0.1:{port}")] {
            dashboard.clear();
            let reply = get(port, "/api/config", &[("host", &host)]).await;
            assert_eq!(reply.status, 200);
            let requests = dashboard.requests();
            assert_eq!(requests.len(), 1);
            assert_eq!(
                requests[0].header("authorization"),
                Some("Bearer dash-secret")
            );
        }
        channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn serves_an_operator_configured_host_and_a_trusted_origins_hostname() {
    sb_rt::run(async {
        let dashboard = Dashboard::ok().await;
        let configured = options(&["strada.example"], &["https://portal.example"]);
        let (channel, port, _dir) = started(&dashboard, configured).await;

        let status = async |host: &str| get(port, "/api/config", &[("host", host)]).await.status;
        assert_eq!(status("strada.example").await, 200);
        assert_eq!(status("portal.example").await, 200);
        assert_eq!(status("evil.example").await, 403);
        channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn refuses_the_chat_websocket_handshake_for_a_foreign_host() {
    sb_rt::run(async {
        let dashboard = Dashboard::ok().await;
        let (channel, port, _dir) = started(&dashboard, options(&[], &[])).await;
        let accepted = async |host: String| {
            let socket = Ws::connect(port, "/", &[("host", &host)]).await;
            socket.map(|ws| ws.destroy()).is_ok()
        };
        assert!(!accepted(format!("evil.test:{port}")).await);
        assert!(accepted(format!("127.0.0.1:{port}")).await);
        channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn never_adds_the_dashboard_token_to_a_request_whose_host_is_not_verified() {
    sb_rt::run(async {
        // Defense in depth at the injection site itself, independent of the handler-level
        // gate above.
        let dashboard = Dashboard::ok().await;
        let (channel, _dir) = Setup {
            dashboard_port: f64::from(dashboard.port()),
            options: options(&[], &[]),
            ..Default::default()
        }
        .build();
        let listener = channel.test_proxy_listener();

        get(
            listener.port(),
            "/api/config",
            &[("host", "evil.test:3000")],
        )
        .await;

        let authorization = dashboard
            .requests()
            .first()
            .and_then(|request| request.header("authorization").map(str::to_owned));
        assert_eq!(authorization, None);
    })
    .unwrap();
}
