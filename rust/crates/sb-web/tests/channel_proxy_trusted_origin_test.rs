//! `src/channels/web/channel.proxy-trusted-origin.test.ts`.
//!
//! The dashboard server is not ported: the stand-in applies its
//! `requireTrustedDashboardMutation` gate (loopback origins of its own port and of the portal's).

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::cell::Cell;
use std::rc::Rc;

use common::TempDir;
use common::web::{Dashboard, Recorded, Reply, Setup, http};
use sb_contracts::channels::channel_core_interface::IChannelCore;
use sb_security::security::origin_validation::{OriginCheckOptions, is_allowed_origin};
use sb_web::channels::web::channel::{WebChannel, WebChannelOptions};

const VITE: &str = "http://localhost:5173";
const REVERSE_PROXY: &str = "https://portal.example";

struct Portal {
    channel: WebChannel,
    port: u16,
    _dashboard: Dashboard,
    _dir: TempDir,
}

fn gate(request: &Recorded, own: u16, portal: u16) -> (u16, String, Vec<u8>) {
    let trusted = |value: &str| {
        is_allowed_origin(
            Some(value),
            &OriginCheckOptions {
                self_port: f64::from(own),
                extra_ports: vec![f64::from(portal)],
                allowed_hosts: Vec::new(),
                trusted_origins: Vec::new(),
            },
        )
    };
    let presented = request
        .header("origin")
        .or_else(|| request.header("referer"));
    let (status, body) = match presented.map(trusted) {
        Some(true) => (200, r#"{"markdown":""}"#),
        Some(false) => (403, r#"{"error":"Forbidden"}"#),
        None => (403, r#"{"error":"Trusted same-origin request required"}"#),
    };
    (status, "application/json".to_owned(), body.into())
}

async fn portal() -> Portal {
    let ports: Rc<Cell<(u16, u16)>> = Rc::default();
    let seen = ports.clone();
    let dashboard = Dashboard::start(move |request| {
        let (own, portal) = seen.get();
        gate(request, own, portal)
    })
    .await;
    let (channel, dir) = Setup {
        port: 0.0,
        dashboard_port: f64::from(dashboard.port()),
        options: WebChannelOptions {
            bind_host: Some("127.0.0.1".to_owned()),
            allowed_hosts: Some(Vec::new()),
            trusted_origins: Some(vec![VITE.to_owned(), REVERSE_PROXY.to_owned()]),
            ..Default::default()
        },
        ..Default::default()
    }
    .build();
    channel.connect().await.unwrap();
    let port = channel.bound_port();
    ports.set((dashboard.port(), port));
    Portal {
        channel,
        port,
        _dashboard: dashboard,
        _dir: dir,
    }
}

async fn mutation(port: u16, headers: &[(&str, &str)]) -> Reply {
    let mut all = vec![("Content-Type", "application/json")];
    all.extend_from_slice(headers);
    http(port, "POST", "/api/monitor/export", &all, b"{}").await
}

async fn reaches_the_handler(origin: &str) {
    let portal = portal().await;
    let reply = mutation(portal.port, &[("Origin", origin)]).await;
    assert!(
        !reply
            .text()
            .contains("Trusted same-origin request required")
    );
    assert_eq!(reply.status, 200);
    assert!(reply.json().get("markdown").is_some());
    portal.channel.disconnect().await.unwrap();
}

async fn refuses(origin: &str) {
    let portal = portal().await;
    let reply = mutation(portal.port, &[("Origin", origin)]).await;
    assert_eq!(reply.status, 403);
    portal.channel.disconnect().await.unwrap();
}

#[test]
fn a_mutation_from_the_trusted_origin_vite_reaches_the_dashboards_handler() {
    sb_rt::run(reaches_the_handler(VITE)).unwrap();
}

#[test]
fn a_mutation_from_the_trusted_origin_reverse_proxy_reaches_the_dashboards_handler() {
    sb_rt::run(reaches_the_handler(REVERSE_PROXY)).unwrap();
}

#[test]
fn a_mutation_whose_only_header_is_the_trusted_origins_referer_reaches_it_too() {
    sb_rt::run(async {
        let portal = portal().await;
        let referer = format!("{VITE}/monitor");
        let reply = mutation(portal.port, &[("Referer", &referer)]).await;
        assert_eq!(reply.status, 200);
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn still_serves_the_portals_own_page_as_before() {
    sb_rt::run(async {
        let portal = portal().await;
        let origin = format!("http://127.0.0.1:{}", portal.port);
        let reply = mutation(portal.port, &[("Origin", &origin)]).await;
        assert_eq!(reply.status, 200);
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn the_portal_still_refuses_a_mutation_from_another_local_process() {
    sb_rt::run(refuses("http://localhost:9999")).unwrap();
}

#[test]
fn the_portal_still_refuses_a_mutation_from_the_next_vite_instance() {
    sb_rt::run(refuses("http://localhost:5174")).unwrap();
}

#[test]
fn the_portal_still_refuses_a_mutation_from_a_foreign_site() {
    sb_rt::run(refuses("https://evil.example")).unwrap();
}

#[test]
fn the_portal_still_refuses_a_mutation_from_a_sandboxed_frame() {
    sb_rt::run(refuses("null")).unwrap();
}

#[test]
fn the_portal_does_not_vouch_for_a_header_less_mutation_no_token_is_configured() {
    sb_rt::run(async {
        let portal = portal().await;
        assert_eq!(mutation(portal.port, &[]).await.status, 403);
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}
