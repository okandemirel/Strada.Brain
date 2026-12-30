//! `channels/web/channel.proxy-trusted-origin.test.ts` with the real `DashboardServer` behind
//! the portal, wired the way bootstrap wires them: the dashboard trusts the portal's port and
//! nothing else, and no token is configured.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
#[path = "w10_webt1_support/recorded.rs"]
mod recorded;
#[path = "w10_webt1_support/relay.rs"]
mod relay;
mod w10_web3_server_support;

use common::TempDir;
use common::web::{Reply, Setup, http};
use relay::Relay;
use sb_contracts::channels::channel_core_interface::IChannelCore;
use sb_web::channels::web::channel::{WebChannel, WebChannelOptions};
use w10_web3_server_support::{Server, Setup as DashboardSetup, no_identities};

const VITE: &str = "http://localhost:5173";
const REVERSE_PROXY: &str = "https://portal.example";

struct Portal {
    channel: WebChannel,
    port: u16,
    dashboard: Server,
    dashboard_port: u16,
    _dir: TempDir,
}

impl Portal {
    async fn start() -> Self {
        no_identities();
        let relay = Relay::start();
        let (channel, dir) = Setup {
            port: 0.0,
            dashboard_port: f64::from(relay.port()),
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
        let dashboard = DashboardSetup {
            trusted_browser_ports: vec![f64::from(port)],
            bind_host: Some("127.0.0.1".to_owned()),
            allowed_hosts: Some(Vec::new()),
            ..Default::default()
        }
        .build();
        let dashboard_port = dashboard.listen().await;
        relay.point_at(dashboard_port);
        Portal {
            channel,
            port,
            dashboard,
            dashboard_port,
            _dir: dir,
        }
    }

    async fn stop(self) {
        self.channel.disconnect().await.unwrap();
        self.dashboard.stop().await;
        sb_security::channels::web::instance_authorization::set_instance_identity_store(None);
    }
}

async fn mutation(port: u16, headers: &[(&str, &str)]) -> Reply {
    let mut all = vec![("Content-Type", "application/json")];
    all.extend_from_slice(headers);
    http(port, "POST", "/api/monitor/export", &all, b"{}").await
}

async fn reaches_the_handler(origin: &str) {
    let portal = Portal::start().await;
    let reply = mutation(portal.port, &[("Origin", origin)]).await;
    assert!(
        !reply
            .text()
            .contains("Trusted same-origin request required")
    );
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert!(reply.json().get("markdown").is_some(), "{}", reply.text());
    portal.stop().await;
}

async fn refuses(origin: &str) {
    let portal = Portal::start().await;
    let reply = mutation(portal.port, &[("Origin", origin)]).await;
    assert_eq!(reply.status, 403);
    portal.stop().await;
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
        let portal = Portal::start().await;
        let referer = format!("{VITE}/monitor");
        let reply = mutation(portal.port, &[("Referer", &referer)]).await;
        assert_eq!(reply.status, 200);
        portal.stop().await;
    })
    .unwrap();
}

#[test]
fn still_serves_the_portals_own_page_as_before() {
    sb_rt::run(async {
        let portal = Portal::start().await;
        let origin = format!("http://127.0.0.1:{}", portal.port);
        let reply = mutation(portal.port, &[("Origin", &origin)]).await;
        assert_eq!(reply.status, 200);
        portal.stop().await;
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
        let portal = Portal::start().await;
        assert_eq!(mutation(portal.port, &[]).await.status, 403);
        portal.stop().await;
    })
    .unwrap();
}

#[test]
fn the_dashboard_itself_still_trusts_no_proxy_origin_only_the_portals_vouching_gets_through() {
    sb_rt::run(async {
        let portal = Portal::start().await;
        let direct = mutation(portal.dashboard_port, &[("Origin", REVERSE_PROXY)]).await;
        assert_eq!(direct.status, 403);

        let headerless = mutation(portal.dashboard_port, &[]).await;
        assert_eq!(headerless.status, 403);
        assert!(
            headerless
                .text()
                .contains("Trusted same-origin request required")
        );
        portal.stop().await;
    })
    .unwrap();
}

/// Status and body of every request, as the original answers it.
#[test]
fn answers_each_request_as_the_original_does() {
    sb_rt::run(async {
        let portal = Portal::start().await;
        let original = recorded::recorded("proxy");
        let cases = original.as_array().unwrap();
        assert_eq!(cases.len(), 11);
        for case in cases {
            let own = format!("http://127.0.0.1:{}", portal.port);
            let headers: Vec<(&str, &str)> = case["headers"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(name, value)| {
                    let value = value.as_str().unwrap();
                    (name.as_str(), if value == "<own>" { &own } else { value })
                })
                .collect();
            let port = if case["to"] == "portal" {
                portal.port
            } else {
                portal.dashboard_port
            };
            let reply = mutation(port, &headers).await;
            assert_eq!(f64::from(reply.status), case["status"], "{}", case["name"]);
            assert_eq!(reply.text(), case["body"], "{}", case["name"]);
        }
        portal.stop().await;
    })
    .unwrap();
}
