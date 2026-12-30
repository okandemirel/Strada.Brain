//! `dashboard/server.test.ts`: the cases on a shared instance, the chunked request body and
//! `maskSensitiveConfig`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web3_server_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_web::channels::web::transport::http::Exchange;
use sb_web::dashboard::server::{DaemonWiring, ExtendedServices, mask_sensitive_config};
use sb_web::dashboard::test_hooks::serve;
use serde_json::{Value, json};

use w10_web3_server_support::daemon::Daemon;
use w10_web3_server_support::fakes::js;
use w10_web3_server_support::*;

fn case<F: std::future::Future<Output = ()> + 'static>(body: F) {
    sb_rt::run(body).unwrap();
}

/// A tokenless dashboard with a live daemon loop, as the portal's is.
async fn tokenless() -> (Server, u16, Daemon) {
    let s = server();
    let daemon = Daemon::new();
    s.server.set_daemon_context(DaemonWiring {
        heartbeat_loop: Some(daemon.context.heartbeat_loop.clone()),
        ..Default::default()
    });
    let port = s.listen().await;
    (s, port, daemon)
}

async fn post(port: u16, path: &str, profile: Option<&str>) -> Reply {
    post_as(port, path, profile, "{}").await
}

#[test]
fn refuses_a_guest_and_an_unidentified_caller_post_api_daemon_stop() {
    case(async {
        shared_instance();
        let (s, port, daemon) = tokenless().await;
        let guest = post(port, "/api/daemon/stop", Some(GUEST)).await;
        assert_eq!(guest.status, 403);
        assert!(guest.text().contains(GUEST), "{}", guest.text());
        assert_eq!(post(port, "/api/daemon/stop", None).await.status, 403);
        // A refusal touches nothing.
        assert_eq!(daemon.calls.count("stop"), 0);
        assert_eq!(
            post(port, "/api/daemon/stop", Some(OWNER)).await.status,
            200
        );
        assert_eq!(daemon.calls.count("stop"), 1);
        s.stop().await;
    });
}

#[test]
fn covers_every_entry_to_the_same_powers_not_just_daemon_stop() {
    case(async {
        shared_instance();
        let (s, port, daemon) = tokenless().await;
        for path in [
            "/api/daemon/start",
            "/api/user/autonomous",
            "/api/providers/switch",
            "/api/settings/rate-limits",
            "/api/budget/config",
            "/api/routing/preset",
            "/api/models/refresh",
            "/api/personality/switch",
            "/api/skills/install",
            "/api/vaults",
            "/api/update",
            "/api/mcp/reconnect",
            "/api/deployment/check",
        ] {
            assert_eq!(post(port, path, Some(GUEST)).await.status, 403, "{path}");
        }
        assert_eq!(daemon.calls.count("start"), 0);
        s.stop().await;
    });
}

#[test]
fn leaves_reads_and_a_callers_own_traffic_alone() {
    case(async {
        shared_instance();
        let (s, port, _daemon) = tokenless().await;
        let mut request = as_profile(GUEST);
        request.push(("Origin".to_owned(), format!("http://localhost:{port}")));
        let status = send(port, "GET", "/api/daemon", &request, "").await;
        assert_eq!(status.status, 200);
        s.stop().await;
    });
}

#[test]
fn keeps_the_instance_that_has_issued_no_web_identity_working_with_no_headers() {
    case(async {
        no_identities();
        let (s, port, daemon) = tokenless().await;
        assert_eq!(post(port, "/api/daemon/stop", None).await.status, 200);
        assert_eq!(daemon.calls.count("stop"), 1);
        s.stop().await;
    });
}

#[test]
fn answers_503_when_the_identity_state_cannot_be_read() {
    case(async {
        sb_security::channels::web::instance_authorization::set_instance_identity_store(Some(
            Rc::new(Broken),
        ));
        let (s, port, daemon) = tokenless().await;
        let reply = post(port, "/api/daemon/stop", Some(OWNER)).await;
        assert_eq!(reply.status, 503);
        assert_eq!(daemon.calls.count("stop"), 0);
        s.stop().await;
    });
}

/// A profile store that keeps what it was told to set.
#[derive(Default)]
struct Autonomy(RefCell<Vec<(String, bool)>>);

impl sb_memory::memory::unified::user_profile_store::AutonomousModeStore for Autonomy {
    fn set_autonomous_mode(
        &self,
        chat_id: &str,
        enabled: bool,
        _: Option<f64>,
    ) -> sb_memory::memory::unified::user_profile_store::SetFuture {
        self.0.borrow_mut().push((chat_id.to_owned(), enabled));
        Box::pin(std::future::ready(Ok(())))
    }
    fn is_autonomous_mode(
        &self,
        _: &str,
    ) -> sb_memory::memory::unified::user_profile_store::StateFuture {
        Box::pin(std::future::ready(Ok(Default::default())))
    }
}

impl sb_web::dashboard::server_types::DashboardUserProfileStore for Autonomy {}

#[test]
fn does_not_change_a_victims_autonomous_mode_through_a_suffixed_path() {
    case(async {
        shared_instance();
        let s = server();
        let store = Rc::new(Autonomy::default());
        s.server.register_extended_services(ExtendedServices {
            user_profile_store: Some(store.clone()),
            ..Default::default()
        });
        let port = s.listen().await;
        let body = r#"{"enabled":true}"#;
        // The suffix, as a guest and as the owner: it is not a route, for anybody.
        for who in [GUEST, OWNER] {
            let path = "/api/user/autonomousXYZ?chatId=victim";
            let reply = post_as(port, path, Some(who), body).await;
            assert_eq!(store.0.borrow().len(), 0);
            assert!(reply.status >= 400, "{who}: {}", reply.status);
        }
        let path = "/api/user/autonomous?chatId=victim";
        assert_eq!(post_as(port, path, Some(GUEST), body).await.status, 403);
        assert_eq!(store.0.borrow().len(), 0);
        assert_eq!(post_as(port, path, Some(OWNER), body).await.status, 200);
        assert_eq!(store.0.borrow().len(), 1);
        s.stop().await;
    });
}

/// `text` in pieces, cut inside the first occurrence of each of `characters`.
fn split_inside<'a>(text: &'a str, characters: &[&str]) -> Vec<&'a [u8]> {
    let bytes = text.as_bytes();
    let mut cuts: Vec<usize> = characters
        .iter()
        .map(|c| text.find(c).unwrap() + 1)
        .collect();
    cuts.sort_unstable();
    let mut pieces = Vec::new();
    let mut from = 0;
    for cut in cuts {
        assert!(!text.is_char_boundary(cut));
        pieces.push(&bytes[from..cut]);
        from = cut;
    }
    pieces.push(&bytes[from..]);
    pieces
}

#[test]
fn hands_the_route_the_text_the_client_sent() {
    use std::io::{Read, Write};
    case(async {
        no_identities();
        let got: Rc<RefCell<Option<sb_js::json::Value>>> = Rc::default();
        let kept = got.clone();
        let listener = serve(Rc::new(move |ex: Exchange| {
            let kept = kept.clone();
            sb_rt::detach("body", async move {
                let parsed =
                    sb_web::dashboard::json_body::read_json_body(&ex.body, &ex.res, 12_288).await;
                // Nothing was answered by the read.
                assert!(!ex.res.headers_sent());
                *kept.borrow_mut() = parsed;
                ex.res.write_head(200, &[]).unwrap();
                ex.res.end(b"");
                Ok(())
            });
        }))
        .unwrap();
        let port = listener.port();
        let content = "Kısa ve öz yanıt ver. 日本語で答えないで。";
        let text = json!({"name": "kişilik", "content": content}).to_string();
        // Each piece is its own write, with a pause, so each is its own read.
        let client = std::thread::spawn(move || {
            let mut socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            socket.set_nodelay(true).unwrap();
            write!(
                socket,
                "POST / HTTP/1.1\r\nHost: localhost:{port}\r\nContent-Type: application/json\r\n\
                 Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            for piece in split_inside(&text, &["ş", "ı", "日"]) {
                write!(socket, "{:x}\r\n", piece.len()).unwrap();
                socket.write_all(piece).unwrap();
                socket.write_all(b"\r\n").unwrap();
                socket.flush().unwrap();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            socket.write_all(b"0\r\n\r\n").unwrap();
            let mut answer = String::new();
            socket.read_to_string(&mut answer).unwrap();
            answer
        });
        until("the body", || {
            got.borrow().is_some() && client.is_finished()
        })
        .await;
        assert!(client.join().unwrap().starts_with("HTTP/1.1 200"));
        assert_eq!(
            got.borrow().clone().unwrap(),
            js(&json!({"name": "kişilik", "content": content}))
        );
        drop(listener.close());
    });
}

#[test]
fn walks_arrays_a_credential_inside_mcp_servers_is_masked_like_a_top_level_one() {
    // Built, not literal, so no scanner takes the fixture for a live key.
    let pat = ["ghp_", &"a1".repeat(18)].concat();
    let opaque = "opaque-credential-without-a-known-shape";
    let config = js(&json!({
        "obsidian.apiKey": "0123456789abcdef",
        "mcpServers": [{"name": "github", "command": "npx",
            "args": ["-y", "server-github", "--token", pat],
            "env": {"GITHUB_PERSONAL_ACCESS_TOKEN": pat, "GH_HOST": opaque}}]
    }));
    let masked = mask_sensitive_config(config.as_object().unwrap());
    let served = sb_js::json::stringify(&sb_js::json::Value::Object(masked)).unwrap();
    assert!(!served.contains(&pat));
    // An env value is a credential whatever the variable is called.
    assert!(!served.contains(opaque));
    let masked: Value = serde_json::from_str(&served).unwrap();
    assert_eq!(masked["obsidian.apiKey"], "0123***cdef");
    let entry = &masked["mcpServers"][0];
    assert_eq!(entry["name"], "github");
    assert_eq!(entry["command"], "npx");
    // The env keys stay, in their order.
    let (_, env) = served.split_once(r#""env":{"#).unwrap();
    assert_eq!(entry["env"].as_object().unwrap().len(), 2);
    assert!(env.find("GITHUB_PERSONAL_ACCESS_TOKEN").unwrap() < env.find("GH_HOST").unwrap());
}
