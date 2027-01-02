//! `channel.test.ts`: the HTTP surface, the CSP, `/api/campaign`, `claimsChatId` and file
//! delivery.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::TempDir;
use common::web::{Reply, Setup, TestPortal, Ws, get, http};
use sb_contracts::channels::channel_core_interface::{IChannelCore, IChannelRichMessaging};
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::Value as JsValue;
use sb_js::whatwg_url::parse_url;
use sb_web::channels::web::channel::{WebChannel, get_canonical_web_redirect_target};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn portal() -> TestPortal {
    TestPortal::new(Setup::default())
}

// ─── HTTP surface ────────────────────────────────────────────────────────────

/// A portal whose `staticDir` is a directory of its own.
fn serving(files: &[(&str, &str)]) -> (TestPortal, TempDir) {
    let dir = TempDir::new("strada-web-static-");
    for (name, content) in files {
        let path = std::path::PathBuf::from(dir.join(name));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    let portal = portal();
    portal.channel.set_static_dir(dir.path());
    (portal, dir)
}

#[test]
fn falls_back_to_index_html_for_a_client_side_route_that_has_no_file_on_disk() {
    sb_rt::run(async {
        let index = "<!doctype html><title>portal</title>";
        let (portal, _dir) = serving(&[("index.html", index)]);

        let res = get(portal.port, "/admin/dashboard", &[]).await;

        assert_eq!(res.status, 200);
        assert_eq!(res.header("content-type"), Some("text/html; charset=utf-8"));
        // The whole body, as declared: the stream ran to completion.
        assert_eq!(res.text(), index);
    })
    .unwrap();
}

#[test]
fn still_serves_a_real_static_asset_with_its_mime_type() {
    sb_rt::run(async {
        let (portal, _dir) = serving(&[
            ("index.html", "<!doctype html>"),
            ("assets/app.js", "console.log(1)"),
        ]);

        let res = get(portal.port, "/assets/app.js?v=1", &[]).await;

        assert_eq!(res.status, 200);
        assert_eq!(
            res.header("content-type"),
            Some("application/javascript; charset=utf-8")
        );
        assert_eq!(res.text(), "console.log(1)");
    })
    .unwrap();
}

#[test]
fn answers_404_when_the_portal_build_index_html_is_missing_instead_of_tearing_the_socket() {
    sb_rt::run(async {
        let (portal, _dir) = serving(&[]);

        let res = get(portal.port, "/setup", &[]).await;

        assert_eq!(res.status, 404);
        assert_eq!(res.text(), "Not Found");
    })
    .unwrap();
}

#[test]
fn serves_health_without_requiring_the_static_app_or_dashboard_proxy() {
    sb_rt::run(async {
        let portal = portal();
        let res = get(portal.port, "/health", &[]).await;
        assert_eq!(res.status, 200);
        assert_eq!(res.json()["status"], "degraded");
        assert_eq!(res.json()["channel"], "web");
    })
    .unwrap();
}

#[test]
fn strips_stale_setup_handoff_query_params_from_the_root_url() {
    assert_eq!(
        get_canonical_web_redirect_target("/?strada-setup=1&t=12345").as_deref(),
        Some("/")
    );
}

#[test]
fn preserves_unrelated_query_params_and_hashes_when_removing_stale_setup_mode() {
    assert_eq!(
        get_canonical_web_redirect_target("/dashboard?foo=bar&strada-setup=1&t=99#memory")
            .as_deref(),
        Some("/dashboard?foo=bar#memory")
    );
}

#[test]
fn returns_null_when_no_stale_setup_query_is_present() {
    assert_eq!(
        get_canonical_web_redirect_target("/dashboard?foo=bar"),
        None
    );
}

fn keeps_the_redirect_on_this_origin(url: &str) {
    let target = get_canonical_web_redirect_target(url).expect(url);
    assert!(target.starts_with('/'), "{target}");
    assert!(!target.starts_with("//"), "{target}");
    assert!(!target.starts_with("/\\"), "{target}");
    // Resolved the way a browser resolves Location, it stays on the origin.
    let resolved = parse_url(&target, Some("http://127.0.0.1:3000")).unwrap();
    assert!(
        resolved.href.starts_with("http://127.0.0.1:3000/"),
        "{}",
        resolved.href
    );
    assert!(!target.contains("strada-setup"), "{target}");
}

#[test]
fn keeps_the_setup_link_redirect_for_x_other_example_page_strada_setup_1_on_this_origin() {
    keeps_the_redirect_on_this_origin("//x//other.example/page?strada-setup=1");
}

#[test]
fn keeps_the_setup_link_redirect_for_other_example_page_strada_setup_1_on_this_origin() {
    keeps_the_redirect_on_this_origin("//other.example/page?strada-setup=1");
}

#[test]
fn keeps_the_setup_link_redirect_for_three_slashes_other_example_strada_setup_1_on_this_origin() {
    keeps_the_redirect_on_this_origin("///other.example?strada-setup=1");
}

#[test]
fn keeps_the_setup_link_redirect_for_backslash_other_example_page_strada_setup_1_on_this_origin() {
    keeps_the_redirect_on_this_origin("/\\other.example/page?strada-setup=1");
}

#[test]
fn keeps_the_setup_link_redirect_for_http_other_example_page_strada_setup_1_on_this_origin() {
    keeps_the_redirect_on_this_origin("http://other.example/page?strada-setup=1");
}

// ─── CSP drift guard ─────────────────────────────────────────────────────────

/// The `Content-Security-Policy` a response carries (`WebChannel.SECURITY_HEADERS`).
async fn csp() -> String {
    let portal = portal();
    let res = get(portal.port, "/api/campaign", &[]).await;
    res.header("content-security-policy").unwrap().to_owned()
}

fn sources(csp: &str, directive: &str) -> Vec<String> {
    csp.split(';')
        .find_map(|part| part.trim().strip_prefix(directive))
        .map(|rest| rest.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// Standard base64 with padding.
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let mut n = 0u32;
        for (i, byte) in chunk.iter().enumerate() {
            n |= u32::from(*byte) << (16 - 8 * i);
        }
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ABC[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[test]
fn script_src_contains_the_correct_inline_script_hash_and_no_unsafe_inline() {
    sb_rt::run(async {
        let index = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../web-portal/index.html"
        );
        let html = std::fs::read_to_string(index).unwrap();
        // The inner text of the single inline (non-src) <script> element.
        let inline: Vec<&str> = html
            .split("<script>")
            .skip(1)
            .filter_map(|rest| rest.split_once("</script>").map(|(text, _)| text))
            .filter(|text| !text.is_empty() && !text.contains('<'))
            .collect();
        assert!(
            !inline.is_empty(),
            "no inline <script> in web-portal/index.html"
        );

        let expected = format!("'sha256-{}'", base64(&Sha256::digest(inline[0])));
        let script_src = sources(&csp().await, "script-src ");
        assert!(script_src.contains(&expected), "{script_src:?}");
        assert!(!script_src.contains(&"'unsafe-inline'".to_owned()));
    })
    .unwrap();
}

#[test]
fn worker_src_admits_the_portals_same_origin_module_workers() {
    sb_rt::run(async {
        let worker_src = sources(&csp().await, "worker-src ");
        assert!(worker_src.contains(&"'self'".to_owned()));
        assert!(worker_src.contains(&"blob:".to_owned()));
    })
    .unwrap();
}

#[test]
fn allows_no_third_party_script_or_font_origin() {
    sb_rt::run(async {
        let csp = csp().await;
        for directive in ["script-src ", "font-src "] {
            let third_party: Vec<String> = sources(&csp, directive)
                .into_iter()
                .filter(|s| s.starts_with("http:") || s.starts_with("https:"))
                .collect();
            assert!(third_party.is_empty(), "{directive}{third_party:?}");
        }
    })
    .unwrap();
}

// ─── /api/campaign ───────────────────────────────────────────────────────────

fn parsed(value: &Value) -> JsValue {
    sb_js::json::parse(&value.to_string()).unwrap()
}

/// A provider answering `answer(measure)`; returns the `measure` of each call.
fn provide(
    channel: &WebChannel,
    answer: impl Fn(bool) -> Result<Value, String> + 'static,
) -> Rc<RefCell<Vec<bool>>> {
    let calls: Rc<RefCell<Vec<bool>>> = Rc::default();
    let seen = calls.clone();
    channel.set_build_status_provider(Some(Rc::new(move |measure| {
        seen.borrow_mut().push(measure);
        let answer = answer(measure)
            .map(|value| parsed(&value))
            .map_err(AppError::new);
        let answer: LocalFuture<'static, Result<JsValue, AppError>> =
            Box::pin(async move { answer });
        answer
    })));
    calls
}

#[test]
fn answers_503_not_a_proxy_403_or_an_empty_object_when_no_provider_is_registered() {
    sb_rt::run(async {
        let portal = portal();
        let res = get(portal.port, "/api/campaign", &[]).await;
        assert_eq!(res.status, 503);
        let error = res.json()["error"].as_str().unwrap().to_owned();
        assert!(error.contains("no campaign layer"), "{error}");
    })
    .unwrap();
}

#[test]
fn serves_the_providers_json_and_passes_measure_1_through() {
    sb_rt::run(async {
        let portal = portal();
        let calls = provide(&portal.channel, |measure| {
            let measurement = measure.then(|| json!({ "measured": true }));
            Ok(json!({
                "campaign": { "id": "camp_1" },
                "guardian": null,
                "measurement": measurement,
            }))
        });

        let plain = get(portal.port, "/api/campaign", &[]).await;
        assert_eq!(plain.status, 200);
        let cache = plain.header("cache-control").unwrap();
        assert!(
            cache.contains("no-store") || cache.contains("no-cache"),
            "{cache}"
        );
        assert_eq!(
            plain.json(),
            json!({ "campaign": { "id": "camp_1" }, "guardian": null, "measurement": null })
        );
        assert_eq!(calls.borrow().last(), Some(&false));

        let measured = get(portal.port, "/api/campaign?measure=1", &[]).await;
        assert_eq!(measured.json()["measurement"], json!({ "measured": true }));
        assert_eq!(calls.borrow().last(), Some(&true));

        let posted: Reply = http(portal.port, "POST", "/api/campaign", &[], b"").await;
        assert_eq!(posted.status, 405);
    })
    .unwrap();
}

#[test]
fn reports_a_provider_failure_as_500_with_the_cause() {
    sb_rt::run(async {
        let portal = portal();
        provide(&portal.channel, |_| Err("campaigns.db locked".to_owned()));
        let res = get(portal.port, "/api/campaign", &[]).await;
        assert_eq!(res.status, 500);
        assert!(
            res.json()["error"]
                .as_str()
                .unwrap()
                .contains("campaigns.db locked")
        );
    })
    .unwrap();
}

#[test]
fn broadcastbuildstatus_pushes_a_campaign_status_frame_to_connected_clients() {
    sb_rt::run(async {
        let portal = portal();
        provide(&portal.channel, |_| {
            Ok(json!({ "campaign": { "id": "camp_2" }, "guardian": null, "measurement": null }))
        });
        let ws = Ws::open(portal.port).await;
        portal.channel.clone().broadcast_build_status().await;
        ws.sync().await;
        // Besides the socket's own `connected` frame.
        let sent = ws.messages().split_off(1);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["type"], "campaign:status");
        assert_eq!(sent[0]["payload"]["campaign"]["id"], "camp_2");
    })
    .unwrap();
}

// ─── claimsChatId ────────────────────────────────────────────────────────────

#[test]
fn claims_uuid_shaped_ids_and_ids_of_live_or_recently_disconnected_clients() {
    sb_rt::run(async {
        let portal = portal();
        let channel = &portal.channel;
        assert_eq!(
            channel.claims_chat_id("6f9619ff-8b86-d011-b42d-00c04fc964ff"),
            Some(true)
        );
        assert_eq!(channel.claims_chat_id("123456789"), Some(false));
        let ws = Ws::open(portal.port).await;
        let chat_id = ws.messages()[0]["chatId"].as_str().unwrap().to_owned();
        channel.test_rename_client(&chat_id, "custom-profile-id");
        assert_eq!(channel.claims_chat_id("custom-profile-id"), Some(true));
        channel.test_add_recently_disconnected("gone-id");
        assert_eq!(channel.claims_chat_id("gone-id"), Some(true));
        assert_eq!(channel.claims_chat_id("cli-local"), Some(false));
    })
    .unwrap();
}

// ─── file delivery ───────────────────────────────────────────────────────────

/// `sendAttachment` to a chat with no socket, whose frame is read off the buffer in place of
/// the original's replaced `sendToClient`.
async fn attach(channel: &WebChannel, attachment: Attachment) -> Value {
    channel.send_attachment("chat-1", attachment).await.unwrap();
    let frames = channel.test_pending_delivery("chat-1").unwrap();
    serde_json::from_str(frames.last().unwrap()).unwrap()
}

fn file(kind: AttachmentType, name: &str, url: &str, size: Option<f64>) -> Attachment {
    Attachment {
        r#type: kind,
        name: name.to_owned().into(),
        url: Some(url.to_owned()),
        data: None,
        mime_type: None,
        size,
    }
}

/// The token of the `](/attachments/<token>)` link in the frame's text.
fn token(frame: &Value) -> String {
    let text = frame["text"].as_str().unwrap();
    let after = text.split_once("/attachments/").unwrap().1;
    let token = after.split_once(')').unwrap().0;
    assert!(
        !token.is_empty()
            && token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
        "{text}"
    );
    token.to_owned()
}

async fn handle(portal: &TestPortal, token: &str) -> Reply {
    get(portal.port, &format!("/attachments/{token}"), &[]).await
}

#[test]
fn registers_bytes_under_a_token_tells_the_chat_with_a_markdown_image_and_serves_them_once_asked() {
    sb_rt::run(async {
        let portal = portal();
        let png = b"\x89PNG\r\n\x1a\n".to_vec();
        let sent = attach(
            &portal.channel,
            Attachment {
                r#type: AttachmentType::Image,
                name: "frame_00012.png".to_owned().into(),
                url: None,
                data: Some(png.clone()),
                mime_type: Some("image/png".to_owned()),
                size: Some(png.len() as f64),
            },
        )
        .await;
        let token = token(&sent);
        let text = sent["text"].as_str().unwrap();
        assert!(text.contains(&format!("![frame_00012.png](/attachments/{token})")));
        assert!(!text.contains("[Attachment:"));
        // A STRUCTURED FRAME (plan 2.8): the fields say what arrived.
        assert_eq!(sent["type"], "attachment");
        assert_eq!(sent["name"], "frame_00012.png");
        assert_eq!(sent["kind"], "image");
        assert_eq!(sent["mimeType"], "image/png");
        assert_eq!(sent["sizeBytes"], png.len());
        assert_eq!(sent["href"], format!("/attachments/{token}"));

        let out = handle(&portal, &token).await;
        assert_eq!(out.status, 200);
        assert_eq!(out.header("content-type"), Some("image/png"));
        assert!(
            out.header("content-disposition")
                .unwrap()
                .contains("inline")
        );
        assert_eq!(out.body, png);
        // An unknown token is 404.
        assert_eq!(handle(&portal, "nope").await.status, 404);
    })
    .unwrap();
}

#[test]
fn serves_a_local_file_by_path_and_refuses_a_remote_url_as_a_source() {
    sb_rt::run(async {
        let portal = portal();
        let dir = TempDir::new("web-attach-");
        let path = dir.join("HOW_TO_RUN.md");
        std::fs::write(&path, "# How to run\nOpen Assets/Scenes/Main.unity").unwrap();
        let sent = attach(
            &portal.channel,
            file(AttachmentType::Document, "HOW_TO_RUN.md", &path, None),
        )
        .await;
        let token = token(&sent);
        assert!(
            sent["text"]
                .as_str()
                .unwrap()
                .contains("📎 [HOW_TO_RUN.md]")
        );
        assert_eq!(sent["type"], "attachment");
        assert_eq!(sent["kind"], "file");
        assert_eq!(sent["name"], "HOW_TO_RUN.md");
        let out = handle(&portal, &token).await;
        assert_eq!(out.status, 200);
        assert!(
            out.header("content-disposition")
                .unwrap()
                .contains(r#"attachment; filename="HOW_TO_RUN.md""#)
        );
        assert!(out.text().contains("Open Assets/Scenes/Main.unity"));

        let remote = file(
            AttachmentType::Document,
            "evil",
            "https://example.com/x",
            None,
        );
        let sent = attach(&portal.channel, remote).await;
        assert!(sent["text"].as_str().unwrap().contains("not deliverable"));
        // Guard: the undeliverable notice carries no link syntax; it stays a plain text frame.
        assert_eq!(sent["type"], "text");
    })
    .unwrap();
}

#[test]
fn serves_the_attachment_it_registered_after_the_path_is_deleted_replaced_or_symlinked_round_9_24()
{
    sb_rt::run(async {
        let portal = portal();
        let dir = TempDir::new("web-attach-mutable-");
        let report = dir.join("report.md");
        let secret = dir.join("id_rsa");
        std::fs::write(&report, "the report the user was sent").unwrap();
        std::fs::write(&secret, "PRIVATE-KEY-MATERIAL").unwrap();

        let sent = attach(
            &portal.channel,
            file(AttachmentType::Document, "report.md", &report, None),
        )
        .await;
        let token = token(&sent);

        // 1. Deleted: the link still serves what was attached.
        std::fs::remove_file(&report).unwrap();
        let out = handle(&portal, &token).await;
        assert_eq!(out.status, 200);
        assert_eq!(out.text(), "the report the user was sent");

        // 2. Replaced by an unrelated file of the same name.
        std::fs::write(&report, "a completely different document").unwrap();
        assert_eq!(
            handle(&portal, &token).await.text(),
            "the report the user was sent"
        );

        // 3. Swapped for a symlink to something private.
        std::fs::remove_file(&report).unwrap();
        std::os::unix::fs::symlink(&secret, &report).unwrap();
        let out = handle(&portal, &token).await.text();
        assert_eq!(out, "the report the user was sent");
        assert!(!out.contains("PRIVATE-KEY-MATERIAL"));
    })
    .unwrap();
}

const NINE_MIB: usize = 9 * 1024 * 1024;

#[test]
fn serves_a_9_mib_recording_after_its_temp_source_is_deleted_round_10_2() {
    sb_rt::run(async {
        let portal = portal();
        let dir = TempDir::new("web-attach-large-");
        let path = dir.join("gameplay.mp4");
        // Above the 8 MiB inline limit: the by-reference branch.
        let mut bytes = vec![0u8; NINE_MIB];
        bytes[..14].copy_from_slice(b"RECORDING-HEAD");
        bytes[NINE_MIB - 14..].copy_from_slice(b"RECORDING-TAIL");
        std::fs::write(&path, &bytes).unwrap();

        let attachment = file(
            AttachmentType::Document,
            "gameplay.mp4",
            &path,
            Some(NINE_MIB as f64),
        );
        let token = token(&attach(&portal.channel, attachment).await);

        // The pipeline cleans up its temp file the moment the message is out.
        std::fs::remove_file(&path).unwrap();
        let out = handle(&portal, &token).await;
        assert_eq!(out.status, 200);
        assert_eq!(
            out.header("content-length"),
            Some(NINE_MIB.to_string().as_str())
        );
        assert_eq!(out.body.len(), NINE_MIB);
        assert_eq!(&out.body[..14], b"RECORDING-HEAD");
        assert_eq!(&out.body[NINE_MIB - 14..], b"RECORDING-TAIL");
        // …and the same token serves the same bytes again, for as long as it lives.
        assert_eq!(handle(&portal, &token).await.body.len(), NINE_MIB);
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn serves_the_verified_bytes_when_the_file_is_replaced_between_verification_and_the_stream_round_10_2()
 {
    sb_rt::run(async {
        let portal = portal();
        let dir = TempDir::new("web-attach-race-");
        let path = dir.join("recording.mp4");
        std::fs::write(&path, vec![b'A'; NINE_MIB]).unwrap();
        let attachment = file(
            AttachmentType::Document,
            "recording.mp4",
            &path,
            Some(NINE_MIB as f64),
        );
        let token = token(&attach(&portal.channel, attachment).await);

        // The instant the store says the file is the registered one, a NEW file takes its
        // place at that path.
        let replaced = Rc::new(std::cell::Cell::new(0));
        let count = replaced.clone();
        portal
            .channel
            .test_attachment_store()
            .set_after_open(Some(Box::new(move |stored| {
                std::fs::remove_file(stored).unwrap();
                std::fs::write(stored, vec![b'Z'; NINE_MIB]).unwrap();
                count.set(count.get() + 1);
            })));

        let out = handle(&portal, &token).await;
        assert!(replaced.get() > 0, "the window was not opened");
        assert_eq!(out.status, 200);
        assert_eq!(out.body.len(), NINE_MIB);
        assert!(!out.body.windows(64).any(|w| w == [b'Z'; 64]));
        assert_eq!(&out.body[..64], &[b'A'; 64]);
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}
