//! `channel.test.ts`: the origin boundary, the trusted proxy origins, the dashboard proxy and
//! its body limits.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use common::TempDir;
use common::web::{Dashboard, Reply, Setup, Ws, http};
use sb_contracts::channels::channel_core_interface::IChannelCore;
use sb_web::channels::web::channel::{TestListener, WebChannel, WebChannelOptions};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const VITE: &str = "http://localhost:5173";
const AUTONOMOUS: &str = "/api/user/autonomous";

/// A channel whose private `proxyToDashboard` and handshake gate are each reachable.
struct Proxy {
    channel: WebChannel,
    dashboard: Dashboard,
    proxy: TestListener,
    server: TestListener,
    _dir: TempDir,
}

async fn start_with(mut setup: Setup, dashboard: Dashboard) -> Proxy {
    setup.dashboard_port = f64::from(dashboard.port());
    let (channel, dir) = setup.build();
    Proxy {
        proxy: channel.test_proxy_listener(),
        server: channel.test_listener(),
        channel,
        dashboard,
        _dir: dir,
    }
}

async fn start(options: WebChannelOptions) -> Proxy {
    let setup = Setup {
        options,
        ..Default::default()
    };
    start_with(setup, Dashboard::ok().await).await
}

async fn plain() -> Proxy {
    start(WebChannelOptions::default()).await
}

fn token_options() -> WebChannelOptions {
    WebChannelOptions {
        dashboard_auth_token: Some("proxy-secret".to_owned()),
        ..Default::default()
    }
}

fn trusting(origins: &[&str]) -> WebChannelOptions {
    WebChannelOptions {
        trusted_origins: Some(origins.iter().map(|o| (*o).to_owned()).collect()),
        ..Default::default()
    }
}

impl Proxy {
    async fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
        http(self.proxy.port(), method, path, headers, body.as_bytes()).await
    }

    async fn accepts_ws_origin(&self, origin: Option<&str>) -> bool {
        let headers: Vec<(&str, &str)> = origin.map(|o| ("Origin", o)).into_iter().collect();
        Ws::connect(self.server.port(), "/", &headers)
            .await
            .map(|ws| ws.destroy())
            .is_ok()
    }

    /// `POST /api/user/autonomous`, forwarded count cleared first.
    async fn mutate(&self, headers: &[(&str, &str)]) -> Reply {
        self.dashboard.clear();
        self.send("POST", AUTONOMOUS, headers, r#"{"enabled":true}"#)
            .await
    }

    async fn read(&self, headers: &[(&str, &str)]) -> Reply {
        self.dashboard.clear();
        self.send("GET", "/api/metrics", headers, "").await
    }

    fn forwarded(&self) -> usize {
        self.dashboard.requests().len()
    }

    fn sent_header(&self, name: &str) -> Option<String> {
        self.dashboard.requests()[0].header(name).map(str::to_owned)
    }

    fn identity(&self) -> (String, String) {
        let identity = self.channel.test_identity_store().issue(None).unwrap();
        (identity.profile_id, identity.profile_token)
    }
}

// ─── origin boundary (13F6 / 4.8) ────────────────────────────────────────────

#[test]
fn refuses_a_mutable_proxy_request_from_another_loopback_port() {
    sb_rt::run(async {
        let p = plain().await;
        let reply = p.mutate(&[("Origin", "http://127.0.0.1:9999")]).await;
        assert_eq!(p.forwarded(), 0);
        assert_eq!(reply.status, 403);
    })
    .unwrap();
}

/// A write the origin gate would otherwise accept, so only the path decides.
async fn trusted_write(p: &Proxy, url: &str, method: &str) -> Reply {
    p.dashboard.clear();
    let origin = [("Origin", "http://127.0.0.1:3000")];
    p.send(method, url, &origin, r#"{"decisions":[]}"#).await
}

#[test]
fn round_12_10_forwards_a_verified_identity_to_the_dashboard_and_never_a_claimed_one() {
    sb_rt::run(async {
        let p = plain().await;
        let (id, token) = p.identity();
        let url = "/api/workspace/change-review/r1/decisions";
        let headers = |token: &str| {
            [
                ("Origin", "http://127.0.0.1:3000".to_owned()),
                ("x-strada-profile-id", id.clone()),
                ("x-strada-profile-token", token.to_owned()),
            ]
        };
        let send = async |token: &str| {
            p.dashboard.clear();
            let owned = headers(token);
            let borrowed: Vec<(&str, &str)> = owned.iter().map(|(n, v)| (*n, v.as_str())).collect();
            p.send("POST", url, &borrowed, r#"{"decisions":[]}"#).await;
        };
        send(&token).await;
        assert_eq!(p.sent_header("x-strada-profile-id"), Some(id.clone()));
        assert_eq!(p.sent_header("x-strada-profile-token"), Some(token.clone()));

        // A CLAIMED identity this store never issued is not forwarded at all, so the
        // dashboard sees an unattributed request rather than a borrowed one.
        send("not-the-token").await;
        assert_eq!(p.forwarded(), 1);
        assert_eq!(p.sent_header("x-strada-profile-id"), None);
        assert_eq!(p.sent_header("x-strada-profile-token"), None);
    })
    .unwrap();
}

#[test]
fn round_12_11_refuses_a_write_whose_path_is_not_the_path_that_would_act() {
    sb_rt::run(async {
        let p = plain().await;
        for url in [
            "/api/workspace/change-review/../../update",
            "/api/workspace/change-review/%2e%2e/%2e%2e/update",
            "/api/workspace/change-review//r1/decisions",
            "/api/workspace/change-review/r1%2fdecisions",
            "/api/workspace/change-review/r1/decisions/",
            // The bare prefix with its trailing slash is not a route either.
            "/api/workspace/change-review/",
            "/api/workspace/change-review/%",
        ] {
            let reply = trusted_write(&p, url, "POST").await;
            assert_eq!(p.forwarded(), 0, "{url}");
            assert_eq!(reply.status, 400, "{url}");
        }
    })
    .unwrap();
}

#[test]
fn round_12_11_only_the_decisions_route_under_change_review_may_be_written() {
    sb_rt::run(async {
        let p = plain().await;
        for (url, method) in [
            ("/api/workspace/change-review/r1", "POST"),
            ("/api/workspace/change-review/r1/decisions", "DELETE"),
            ("/api/workspace/change-review/r1/decisions", "PUT"),
            ("/api/workspace/change-review/r1/anything-else", "POST"),
        ] {
            let reply = trusted_write(&p, url, method).await;
            assert_eq!(p.forwarded(), 0, "{method} {url}");
            assert_eq!(reply.status, 405, "{method} {url}");
        }
        // …and the one route the portal actually calls still goes through.
        trusted_write(&p, "/api/workspace/change-review/r1/decisions", "POST").await;
        assert!(p.forwarded() > 0);
    })
    .unwrap();
}

#[test]
fn refuses_a_mutable_proxy_request_whose_only_credential_is_a_foreign_port_referer() {
    sb_rt::run(async {
        let p = plain().await;
        let reply = p
            .mutate(&[("Referer", "http://localhost:4321/index.html")])
            .await;
        assert_eq!(p.forwarded(), 0);
        assert_eq!(reply.status, 403);
    })
    .unwrap();
}

#[test]
fn refuses_a_read_only_proxy_get_from_another_loopback_port() {
    sb_rt::run(async {
        let p = plain().await;
        let reply = p.read(&[("Origin", VITE)]).await;
        assert_eq!(p.forwarded(), 0);
        assert_eq!(reply.status, 403);
    })
    .unwrap();
}

#[test]
fn never_forwards_a_foreign_port_origin_referer_to_the_dashboard() {
    sb_rt::run(async {
        let p = plain().await;
        p.read(&[("x-forwarded-for", "127.0.0.1")]).await;
        assert_eq!(p.forwarded(), 1);
        assert_eq!(p.sent_header("Origin"), None);
        assert_eq!(p.sent_header("Referer"), None);
    })
    .unwrap();
}

#[test]
fn refuses_a_chat_websocket_whose_origin_is_another_loopback_port() {
    sb_rt::run(async {
        let p = plain().await;
        assert!(!p.accepts_ws_origin(Some("http://localhost:9999")).await);
        assert!(!p.accepts_ws_origin(Some("http://127.0.0.1:1234")).await);
    })
    .unwrap();
}

#[test]
fn refuses_a_header_only_mutable_proxy_request_that_has_the_token_but_no_identity() {
    sb_rt::run(async {
        let p = start(token_options()).await;
        let reply = p.mutate(&[("Authorization", "Bearer proxy-secret")]).await;
        assert_eq!(p.forwarded(), 0);
        assert_eq!(reply.status, 403);
    })
    .unwrap();
}

#[test]
fn still_accepts_the_portals_own_origin_on_its_own_port() {
    sb_rt::run(async {
        let p = plain().await;
        for origin in ["http://localhost:3000", "http://127.0.0.1:3000"] {
            let reply = p.mutate(&[("Origin", origin)]).await;
            assert_eq!(p.forwarded(), 1, "{origin}");
            assert_eq!(p.sent_header("Origin").as_deref(), Some(origin));
            assert_eq!(reply.status, 200);
        }
    })
    .unwrap();
}

#[test]
fn still_accepts_a_header_less_non_browser_get_and_a_same_port_chat_websocket() {
    sb_rt::run(async {
        let p = plain().await;
        assert!(p.accepts_ws_origin(None).await);
        assert!(p.accepts_ws_origin(Some("http://localhost:3000")).await);
        let reply = p.read(&[]).await;
        assert_eq!(p.forwarded(), 1);
        assert_eq!(reply.status, 200);
    })
    .unwrap();
}

async fn on_the_token_path(token: Option<&str>) -> (Proxy, Reply) {
    let p = start(token_options()).await;
    let (id, issued) = p.identity();
    let reply = p
        .mutate(&[
            ("Authorization", "Bearer proxy-secret"),
            ("x-strada-profile-id", &id),
            ("x-strada-profile-token", token.unwrap_or(&issued)),
        ])
        .await;
    (p, reply)
}

#[test]
fn accepts_the_token_path_when_it_carries_an_identity_this_server_issued() {
    sb_rt::run(async {
        let (p, reply) = on_the_token_path(None).await;
        assert_eq!(p.forwarded(), 1);
        assert_eq!(reply.status, 200);
    })
    .unwrap();
}

#[test]
fn refuses_a_forged_identity_on_the_token_path() {
    sb_rt::run(async {
        let (p, reply) = on_the_token_path(Some("not-the-token")).await;
        assert_eq!(p.forwarded(), 0);
        assert_eq!(reply.status, 403);
    })
    .unwrap();
}

#[test]
fn forwards_a_same_origin_post_of_change_review_decisions_to_the_dashboard() {
    sb_rt::run(async {
        let p = plain().await;
        let url = "/api/workspace/change-review/9f3a1c2d/decisions";
        let body =
            json!({ "decisions": [{ "path": "Assets/Scripts/Existing.cs", "decision": "undo" }] })
                .to_string();
        let headers = [
            ("Origin", "http://127.0.0.1:3000"),
            ("Content-Type", "application/json"),
        ];
        let reply = p.send("POST", url, &headers, &body).await;

        assert_eq!(reply.status, 200);
        assert_eq!(p.forwarded(), 1);
        let forwarded = p.dashboard.requests().remove(0);
        assert_eq!(forwarded.path, url);
        assert_eq!(
            forwarded.header("host"),
            Some(format!("127.0.0.1:{}", p.dashboard.port()).as_str())
        );
        assert_eq!(forwarded.method, "POST");
        assert_eq!(forwarded.body, body.as_bytes());
    })
    .unwrap();
}

#[test]
fn still_refuses_a_change_review_post_from_another_loopback_port() {
    sb_rt::run(async {
        let p = plain().await;
        let url = "/api/workspace/change-review/9f3a1c2d/decisions";
        let origin = [("Origin", "http://127.0.0.1:9999")];
        let reply = p.send("POST", url, &origin, r#"{"decisions":[]}"#).await;
        assert_eq!(p.forwarded(), 0);
        assert_eq!(reply.status, 403);
    })
    .unwrap();
}

#[test]
fn keeps_the_rest_of_api_workspace_read_only() {
    sb_rt::run(async {
        let p = plain().await;
        let url = "/api/workspace/file?path=Assets/Scripts/Existing.cs";
        let reply = p
            .send("POST", url, &[("Origin", "http://127.0.0.1:3000")], "{}")
            .await;
        assert_eq!(p.forwarded(), 0);
        assert_eq!(reply.status, 405);
    })
    .unwrap();
}

// ─── trusted proxy origins (round 10 #19) ────────────────────────────────────

#[test]
fn serves_the_portal_through_its_documented_vite_dev_proxy_origin() {
    sb_rt::run(async {
        let p = start(trusting(&[VITE])).await;
        // The WebSocket handshake the portal opens from the dev server's page.
        assert!(p.accepts_ws_origin(Some(VITE)).await);
        // A mutation (personality switch, autonomous toggle) from that page.
        let mutation = p.mutate(&[("Origin", VITE)]).await;
        assert_eq!(mutation.status, 200);
        assert_eq!(p.forwarded(), 1);
        // A read whose only header is the dev server's Referer.
        let referer = format!("{VITE}/monitor");
        let read = p.read(&[("Referer", &referer)]).await;
        assert_eq!(read.status, 200);
        p.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn serves_an_https_reverse_proxy_origin_on_its_own_port() {
    sb_rt::run(async {
        let p = start(trusting(&["https://portal.example"])).await;
        // 443 is implicit in the configured entry and absent from the browser's header.
        assert!(p.accepts_ws_origin(Some("https://portal.example")).await);
        let mutation = p.mutate(&[("Origin", "https://portal.example")]).await;
        assert_eq!(mutation.status, 200);
        p.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn reads_the_configured_origins_from_web_trusted_origins_when_the_option_is_absent() {
    sb_rt::run(async {
        let setup = Setup {
            env: vec![(
                "WEB_TRUSTED_ORIGINS".to_owned(),
                format!(" {VITE} , https://portal.example "),
            )],
            ..Default::default()
        };
        let p = start_with(setup, Dashboard::ok().await).await;
        assert!(p.accepts_ws_origin(Some(VITE)).await);
        assert!(p.accepts_ws_origin(Some("https://portal.example")).await);
        p.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn still_refuses_an_unrelated_loopback_port_and_the_neighbours_of_the_configured_one() {
    sb_rt::run(async {
        let p = start(trusting(&[VITE])).await;
        for origin in [
            "http://localhost:9999",    // another process on the machine
            "http://127.0.0.1:5174",    // the next Vite instance, not the configured one
            "https://localhost:5173",   // same port, other scheme
            "http://localhost",         // port 80
            "http://evil.example:5173", // same port, other host
        ] {
            assert!(!p.accepts_ws_origin(Some(origin)).await, "{origin}");
            let headers = [("Origin", origin)];
            assert_eq!(p.mutate(&headers).await.status, 403, "{origin}");
            assert_eq!(p.read(&headers).await.status, 403, "{origin}");
        }
        p.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn keeps_the_bound_port_trusted_even_with_a_configured_list() {
    sb_rt::run(async {
        let p = start(trusting(&[VITE])).await;
        assert!(p.accepts_ws_origin(Some("http://127.0.0.1:3000")).await);
        let mutation = p.mutate(&[("Origin", "http://localhost:3000")]).await;
        assert_eq!(mutation.status, 200);
        p.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn drops_a_configured_entry_that_is_not_a_complete_origin_instead_of_widening_the_check() {
    sb_rt::run(async {
        let p = start(trusting(&["localhost:5173", "", "not a url"])).await;
        assert!(!p.accepts_ws_origin(Some(VITE)).await);
        assert!(p.accepts_ws_origin(Some("http://localhost:3000")).await);
        p.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn forwards_the_portals_own_origin_never_the_trusted_proxy_origin_to_the_dashboard() {
    sb_rt::run(async {
        let p = start(trusting(&[VITE])).await;
        let referer = format!("{VITE}/monitor");
        p.mutate(&[("Origin", VITE), ("Referer", &referer)]).await;
        let own = Some("http://127.0.0.1:3000".to_owned());
        assert_eq!(p.sent_header("Origin"), own);
        assert_eq!(p.sent_header("Referer"), own);
        p.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn invents_no_origin_for_a_header_less_read() {
    sb_rt::run(async {
        let p = start(trusting(&[VITE])).await;
        p.read(&[]).await;
        assert_eq!(p.sent_header("Origin"), None);
        assert_eq!(p.sent_header("Referer"), None);
        p.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

// ─── dashboard proxy ─────────────────────────────────────────────────────────

#[test]
fn injects_the_configured_dashboard_bearer_token_for_proxied_requests() {
    sb_rt::run(async {
        let p = start(token_options()).await;
        let reply = p.read(&[]).await;
        assert_eq!(p.forwarded(), 1);
        assert_eq!(
            p.sent_header("Authorization").as_deref(),
            Some("Bearer proxy-secret")
        );
        assert_eq!(reply.status, 200);
    })
    .unwrap();
}

#[test]
fn rejects_mutable_proxy_requests_from_untrusted_origins() {
    sb_rt::run(async {
        let p = plain().await;
        let origin = [("Origin", "https://evil.example")];
        let reply = p
            .send(
                "POST",
                "/api/routing/preset",
                &origin,
                r#"{"preset":"balanced"}"#,
            )
            .await;
        assert_eq!(p.forwarded(), 0);
        assert_eq!(reply.status, 403);
        assert_eq!(reply.json(), json!({ "error": "Forbidden" }));
    })
    .unwrap();
}

#[test]
fn forwards_trusted_origin_metadata_for_mutable_proxied_requests() {
    sb_rt::run(async {
        let p = plain().await;
        let headers = [
            ("Origin", "http://127.0.0.1:3000"),
            ("Referer", "http://127.0.0.1:3000/settings"),
        ];
        let body = r#"{"chatId":"default","enabled":true,"hours":4}"#;
        let reply = p.send("POST", AUTONOMOUS, &headers, body).await;
        assert_eq!(p.forwarded(), 1);
        for (name, value) in headers {
            assert_eq!(p.sent_header(name).as_deref(), Some(value));
        }
        assert_eq!(reply.status, 200);
    })
    .unwrap();
}

/// A dashboard that answers every request with `status` and `body` as JSON.
async fn answering(status: u16, body: &'static str) -> Proxy {
    let dashboard =
        Dashboard::start(move |_| (status, "application/json".to_owned(), body.into())).await;
    start_with(Setup::default(), dashboard).await
}

#[test]
fn proxies_post_api_vaults_register_for_trusted_origins() {
    sb_rt::run(async {
        let p = answering(201, r#"{"id":"generic:abc","status":"indexing"}"#).await;
        let headers = [
            ("Origin", "http://127.0.0.1:3000"),
            ("Referer", "http://127.0.0.1:3000/vaults"),
        ];
        let body = r#"{"name":"demo","rootPath":"/tmp/demo","kind":"generic"}"#;
        let reply = p.send("POST", "/api/vaults", &headers, body).await;
        assert_eq!(p.forwarded(), 1);
        assert_eq!(p.dashboard.requests()[0].method, "POST");
        assert_eq!(reply.status, 201);
    })
    .unwrap();
}

#[test]
fn proxies_delete_api_vaults_id_unregister_for_trusted_origins() {
    sb_rt::run(async {
        let p = answering(200, r#"{"ok":true,"id":"generic:abc"}"#).await;
        let origin = [("Origin", "http://127.0.0.1:3000")];
        let reply = p
            .send("DELETE", "/api/vaults/generic:abc", &origin, "")
            .await;
        assert_eq!(p.forwarded(), 1);
        assert_eq!(p.dashboard.requests()[0].method, "DELETE");
        assert_eq!(reply.status, 200);
    })
    .unwrap();
}

#[test]
fn rejects_post_api_vaults_from_untrusted_origins() {
    sb_rt::run(async {
        let p = plain().await;
        let origin = [("Origin", "https://evil.example")];
        let body = r#"{"name":"demo","rootPath":"/tmp/demo"}"#;
        let reply = p.send("POST", "/api/vaults", &origin, body).await;
        assert_eq!(p.forwarded(), 0);
        assert_eq!(reply.status, 403);
    })
    .unwrap();
}

// ─── body limits (CHN-11) ────────────────────────────────────────────────────

const CANVAS_HEADERS: [(&str, &str); 2] = [
    ("Origin", "http://127.0.0.1:3000"),
    ("Content-Type", "application/json"),
];

#[test]
fn forwards_a_200_kb_canvas_save() {
    sb_rt::run(async {
        let p = plain().await;
        let text = "x".repeat(200 * 1024);
        let body = json!({ "shapes": [{ "id": "s1", "props": { "text": text } }] }).to_string();
        let reply = p
            .send("PUT", "/api/canvas/profile-1", &CANVAS_HEADERS, &body)
            .await;
        assert_eq!(reply.status, 200);
        assert_eq!(p.forwarded(), 1);
        assert!(p.dashboard.requests()[0].body == body.as_bytes());
    })
    .unwrap();
}

#[test]
fn answers_an_over_limit_canvas_save_with_a_real_413_before_the_connection_closes() {
    sb_rt::run(async {
        let p = plain().await;
        let stream = TcpStream::connect(("127.0.0.1", p.proxy.port()))
            .await
            .unwrap();
        let (mut read, mut write) = stream.into_split();
        let size = 4 * 512 * 1024;
        let mut request = format!(
            "PUT /api/canvas/profile-1 HTTP/1.1\r\nHost: localhost:3000\r\n\
             Origin: http://127.0.0.1:3000\r\nContent-Type: application/json\r\n\
             Content-Length: {size}\r\n\r\n"
        )
        .into_bytes();
        request.extend(vec![b'a'; size]);
        let sending = sb_rt::start(async move {
            // The whole upload is taken: the socket was not torn under the sender.
            let sent = write.write_all(&request).await.is_ok();
            (sent, std::rc::Rc::new(write))
        });
        let mut data = Vec::new();
        let mut chunk = vec![0; 65536];
        loop {
            match read.read(&mut chunk).await {
                Ok(0) => break,
                Ok(n) => data.extend(&chunk[..n]),
                Err(error) => panic!("{error}"),
            }
        }
        let (sent, _write) = sending.await;
        assert!(sent);

        assert_eq!(p.forwarded(), 0);
        let text = String::from_utf8_lossy(&data);
        assert!(text.starts_with("HTTP/1.1 413"), "{text}");
        assert!(text.contains("\r\nConnection: close\r\n"), "{text}");
        let start = text.find('{').unwrap();
        let end = text.rfind('}').unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text[start..=end]).unwrap(),
            json!({ "error": "Request body too large", "limitBytes": 1_048_576 })
        );
    })
    .unwrap();
}

#[test]
fn keeps_the_64_kb_cap_for_other_proxied_routes_guard() {
    sb_rt::run(async {
        let p = plain().await;
        let body = "a".repeat(65 * 1024);
        let reply = p.send("POST", AUTONOMOUS, &CANVAS_HEADERS, &body).await;
        assert_eq!(p.forwarded(), 0);
        assert_eq!(reply.status, 413);
    })
    .unwrap();
}
