//! `channel.test.ts`: two identities on one instance, attachment ownership across a restart and
//! the ways around the owner check.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::TempDir;
use common::web::{
    Dashboard, Reply, Session, Setup, TestPortal, Ws, close_socket, connect_profile, get,
    handshake, http, session_with,
};
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver,
    IChannelRichMessaging, IChannelSender,
};
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::{AppError, LocalFuture};
use sb_web::channels::web::channel::{WebChannel, WebChannelOptions};
use sb_web::channels::web::identity_issue_limiter::IdentityIssueLimiter;
use serde_json::{Value, json};

fn portal() -> TestPortal {
    TestPortal::new(Setup::default())
}

/// A live socket holding `profile_id`, with the token that proves it.
struct Person {
    ws: Ws,
    profile_id: String,
    profile_token: String,
    chat_id: String,
    reconnect_token: String,
}

impl Person {
    async fn connect(portal: &TestPortal, profile_id: &str) -> Self {
        let Session {
            ws,
            connected,
            chat_id,
            reconnect_token,
        } = connect_profile(&portal.channel, portal.port, Some(profile_id)).await;
        let text = |key: &str| connected[key].as_str().unwrap().to_owned();
        Self {
            profile_id: text("profileId"),
            profile_token: text("profileToken"),
            ws,
            chat_id,
            reconnect_token,
        }
    }

    fn headers(&self) -> [(&str, &str); 2] {
        [
            ("x-strada-profile-id", &self.profile_id),
            ("x-strada-profile-token", &self.profile_token),
        ]
    }

    fn frames(&self, kind: &str) -> Vec<Value> {
        self.ws.of_type(kind)
    }

    /// The `text` frames, joined.
    fn text(&self) -> String {
        joined_texts(&self.ws)
    }

    /// Sends a frame and lets what it started run.
    async fn send(&self, payload: Value) {
        act(&self.ws, payload).await;
    }

    async fn say(&self, text: &str) {
        self.send(json!({ "type": "message", "text": text })).await;
    }
}

async fn act(ws: &Ws, payload: Value) {
    ws.send_and_sync(&payload).await;
    sb_rt::sleep(20.0).await;
}

fn joined_texts(ws: &Ws) -> String {
    ws.of_type("text")
        .iter()
        .map(|f| f["text"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

fn dump(ws: &Ws) -> String {
    Value::Array(ws.messages()).to_string()
}

fn seen_messages(channel: &WebChannel) -> Rc<RefCell<Vec<String>>> {
    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let into = seen.clone();
    channel.on_message(Rc::new(move |message| {
        into.borrow_mut().push(message.text.to_string_lossy());
        let done: LocalFuture<'static, Result<(), AppError>> = Box::pin(async { Ok(()) });
        done
    }));
    seen
}

type Emitted = Rc<RefCell<Vec<(String, Value)>>>;

fn emitter(channel: &WebChannel) -> Emitted {
    let calls: Emitted = Rc::default();
    let seen = calls.clone();
    channel.set_workspace_bus_emitter(Some(Rc::new(move |name, data| {
        let data = serde_json::from_str(&sb_js::json::stringify(&data).unwrap()).unwrap();
        seen.borrow_mut().push((name.to_owned(), data));
        None
    })));
    calls
}

/// The resolver that knows one task's chat, or none at all.
fn task_owner(channel: &WebChannel, known: Option<(&'static str, String)>) {
    channel.set_task_owner_resolver(Rc::new(move |asked| {
        let found = known
            .as_ref()
            .filter(|(task, _)| asked == *task)
            .map(|(_, owner)| owner.clone());
        let answer: LocalFuture<'static, Result<Option<String>, AppError>> =
            Box::pin(async move { Ok(found) });
        answer
    }));
}

// ─── two identities (plan 6.14) ──────────────────────────────────────────────

const OWNER_ID: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const GUEST_ID: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

/// Owner first (the first identity an instance issues owns it), guest second.
async fn two_identities(portal: &TestPortal) -> (Person, Person) {
    let owner = Person::connect(portal, OWNER_ID).await;
    let guest = Person::connect(portal, GUEST_ID).await;
    (owner, guest)
}

#[test]
fn makes_the_first_identity_the_instance_owner_and_every_later_one_a_guest() {
    sb_rt::run(async {
        let portal = portal();
        let (owner, guest) = two_identities(&portal).await;
        let store = portal.channel.test_identity_store();
        assert_eq!(
            store.owner_profile_id().unwrap(),
            Some(owner.profile_id.clone())
        );
        assert!(store.is_owner(Some(&owner.profile_id)).unwrap());
        assert!(!store.is_owner(Some(&guest.profile_id)).unwrap());
        assert_eq!(store.count().unwrap(), 2.0);
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn delivers_each_identitys_monitor_frames_chat_frames_and_confirmations_only_to_its_own_socket() {
    sb_rt::run(async {
        let portal = portal();
        let channel = &portal.channel;
        let (owner, guest) = two_identities(&portal).await;

        let nodes = json!([{ "id": "n1", "task": "owner-secret-request" }]);
        channel.broadcast_raw(
            &json!({
                "type": "monitor:dag_init",
                "payload": { "rootId": "ep-owner", "nodes": nodes },
                "origin": owner.profile_id,
                "timestamp": 1,
            })
            .to_string(),
        );
        channel
            .send_text(&owner.chat_id, &"owner-secret-answer".into())
            .await
            .unwrap();
        let asking = channel.clone();
        let chat_id = owner.chat_id.clone();
        let confirmation = sb_rt::start(async move {
            asking
                .request_confirmation(ConfirmationRequest {
                    chat_id,
                    user_id: None,
                    question: "owner-secret-question".into(),
                    options: vec!["yes".into(), "no".into()],
                    details: None,
                })
                .await
        });
        owner.ws.wait_type("confirmation").await;
        guest.ws.sync().await;

        assert_eq!(owner.frames("monitor:dag_init").len(), 1);
        assert!(owner.frames("text").iter().any(|f| f["text"] == "owner-secret-answer"));
        assert_eq!(owner.frames("confirmation").len(), 1);

        assert_eq!(guest.frames("monitor:dag_init").len(), 0);
        assert_eq!(guest.frames("confirmation").len(), 0);
        assert!(!dump(&guest.ws).contains("owner-secret"));

        // …and the guest cannot answer the owner's confirmation either.
        let confirm_id = owner.frames("confirmation")[0]["confirmId"].clone();
        let response = |option: &str| {
            json!({ "type": "confirmation_response", "confirmId": confirm_id, "option": option })
        };
        guest.send(response("yes")).await;
        assert_eq!(guest.frames("confirmation_ack").len(), 0);
        assert!(confirmation.peek().is_none());

        // The owner's own answer still settles it.
        owner.ws.send(&response("no"));
        assert_eq!(confirmation.await.unwrap(), "no");
        channel.disconnect().await.unwrap();
    })
    .unwrap();
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

fn attachment(kind: AttachmentType, name: &str, mime: Option<&str>, data: &[u8]) -> Attachment {
    Attachment {
        r#type: kind,
        name: name.to_owned().into(),
        url: None,
        data: Some(data.to_vec()),
        mime_type: mime.map(str::to_owned),
        size: Some(data.len() as f64),
    }
}

/// The `href` of the attachment frame `to` is sent.
async fn deliver(channel: &WebChannel, to: &Person, attached: Attachment) -> String {
    channel
        .send_attachment(&to.chat_id, attached)
        .await
        .unwrap();
    let frame = to.ws.wait_type("attachment").await;
    frame["href"].as_str().unwrap().to_owned()
}

fn owner_frame() -> Attachment {
    attachment(
        AttachmentType::Image,
        "owner-frame.png",
        Some("image/png"),
        PNG,
    )
}

fn token_of(href: &str) -> &str {
    href.strip_prefix("/attachments/")
        .unwrap()
        .split('?')
        .next()
        .unwrap()
}

fn base64url_text(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[test]
fn refuses_a_guest_the_owners_attachment_by_bare_token_and_with_its_own_identity() {
    sb_rt::run(async {
        let portal = portal();
        let (owner, guest) = two_identities(&portal).await;
        // The link only the owner's socket received carries its own proof.
        let href = deliver(&portal.channel, &owner, owner_frame()).await;
        guest.ws.sync().await;
        assert_eq!(guest.frames("attachment").len(), 0);
        let (path, proof) = href.split_once("?v=").unwrap();
        assert!(
            base64url_text(path.strip_prefix("/attachments/").unwrap()),
            "{href}"
        );
        assert!(base64url_text(proof), "{href}");
        let token = token_of(&href);

        // The owner's own link serves the bytes.
        let mine = get(portal.port, &href, &[]).await;
        assert_eq!(mine.status, 200);
        assert_eq!(mine.body, PNG);

        // The guest read the token off a shared screen: the bare link is refused, and the
        // refusal says who was refused and why.
        let bare = get(portal.port, &format!("/attachments/{token}"), &[]).await;
        assert_eq!(bare.status, 403);
        assert!(bare.text().contains(&owner.profile_id));
        assert!(bare.text().contains("attachment:read"));

        // …and so is the signed link once the guest presents its OWN identity.
        let as_guest = get(portal.port, &href, &guest.headers()).await;
        assert_eq!(as_guest.status, 403);
        assert!(as_guest.text().contains(&guest.profile_id));
        assert!(as_guest.text().contains("guest"));

        // The owner presenting its headers is still served.
        assert_eq!(get(portal.port, &href, &owner.headers()).await.status, 200);
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

/// A portal proxying to a stand-in, its `proxyToDashboard` reachable on its own.
struct Proxied {
    portal: TestPortal,
    proxy: sb_web::channels::web::channel::TestListener,
    dashboard: Dashboard,
}

async fn proxied() -> Proxied {
    let dashboard = Dashboard::ok().await;
    let portal = TestPortal::new(Setup {
        dashboard_port: f64::from(dashboard.port()),
        ..Default::default()
    });
    Proxied {
        proxy: portal.channel.test_proxy_listener(),
        portal,
        dashboard,
    }
}

impl Proxied {
    /// A same-origin `POST /api/settings/env`, as `who`.
    async fn write_setup(&self, who: Option<&Person>, value: &str) -> Reply {
        let mut headers = vec![("Origin", "http://127.0.0.1:3000")];
        if let Some(who) = who {
            headers.extend(who.headers());
        }
        let body = json!({ "ANTHROPIC_API_KEY": value }).to_string();
        http(
            self.proxy.port(),
            "POST",
            "/api/settings/env",
            &headers,
            body.as_bytes(),
        )
        .await
    }

    fn forwarded(&self) -> usize {
        self.dashboard.requests().len()
    }
}

#[test]
fn refuses_a_guests_setup_write_through_the_dashboard_proxy_and_lets_the_owners_through() {
    sb_rt::run(async {
        let p = proxied().await;
        let (owner, guest) = two_identities(&p.portal).await;

        // An impeccable same-origin POST — but from the GUEST identity.
        let refused = p.write_setup(Some(&guest), "invented-guest").await;
        assert_eq!(p.forwarded(), 0);
        assert_eq!(refused.status, 403);
        assert!(refused.text().contains(&guest.profile_id));
        assert!(refused.text().contains("setup:write"));
        assert!(refused.text().contains(&owner.profile_id));

        // The owner's identical write goes through.
        let written = p.write_setup(Some(&owner), "invented-owner").await;
        assert_eq!(p.forwarded(), 1);
        assert_eq!(written.status, 200);

        // An unattributed write is refused too, once the instance IS shared.
        let anon = p.write_setup(None, "invented-anon").await;
        assert_eq!(p.forwarded(), 1);
        assert_eq!(anon.status, 403);
        assert!(anon.text().contains("deny:unidentified"));
        p.portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn keeps_the_single_owner_working_with_the_pair_the_portal_now_attaches() {
    sb_rt::run(async {
        let p = proxied().await;
        let solo = Person::connect(&p.portal, OWNER_ID).await;
        assert_eq!(p.portal.channel.test_identity_store().count().unwrap(), 1.0);

        let written = p.write_setup(Some(&solo), "invented-solo").await;

        assert_eq!(solo.profile_id, OWNER_ID);
        assert_eq!(p.forwarded(), 1);
        assert_eq!(written.status, 200);
        p.portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn refuses_a_guest_cancelling_or_inspecting_the_owners_task_and_names_it() {
    sb_rt::run(async {
        let portal = portal();
        let (owner, guest) = two_identities(&portal).await;
        let seen = seen_messages(&portal.channel);
        task_owner(&portal.channel, Some(("task-owner", owner.chat_id.clone())));

        // The chat-surface cancel: the shorter route to the same power.
        guest
            .send(json!({ "type": "cancel_task", "taskId": "task-owner" }))
            .await;
        assert!(!seen.borrow().contains(&"/cancel task-owner".to_owned()));
        assert!(guest.text().contains(&guest.profile_id));
        assert!(guest.text().contains("task-owner"));

        // Inspecting it (a verify run against the owner's task) is refused as well.
        guest
            .send(json!({
                "type": "verify:check_criterion",
                "taskId": "task-owner",
                "criterionId": "c1",
                "checkType": "build",
            }))
            .await;
        let verdict = guest.frames("verify:check_result").pop().unwrap();
        assert_eq!(verdict["status"], "fail");
        assert!(
            verdict["error"]
                .as_str()
                .unwrap()
                .contains(&guest.profile_id)
        );

        // The owner still cancels its own task.
        owner
            .send(json!({ "type": "cancel_task", "taskId": "task-owner" }))
            .await;
        assert!(seen.borrow().contains(&"/cancel task-owner".to_owned()));
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn refuses_a_guest_instance_control_pause_the_run_switch_provider_autonomous_mode() {
    sb_rt::run(async {
        let portal = portal();
        let (owner, guest) = two_identities(&portal).await;
        let emitted = emitter(&portal.channel);
        let seen = seen_messages(&portal.channel);
        let controls = [
            json!({ "type": "monitor:pause" }),
            json!({ "type": "provider_switch", "provider": "openai", "model": "invented-model" }),
            json!({ "type": "autonomous_toggle", "enabled": true }),
        ];

        for control in &controls {
            guest.send(control.clone()).await;
        }
        assert!(emitted.borrow().is_empty());
        assert!(seen.borrow().is_empty());
        let refusals = guest.text();
        assert!(refusals.contains(&guest.profile_id));
        assert!(refusals.contains(&owner.profile_id));
        assert_eq!(refusals.matches("Refused:").count(), 3);

        // The owner has all three powers.
        for control in &controls {
            owner.send(control.clone()).await;
        }
        assert!(
            emitted
                .borrow()
                .iter()
                .any(|(name, data)| name == "monitor:pause" && data["type"] == "monitor:pause")
        );
        assert_eq!(
            *seen.borrow(),
            ["/model openai/invented-model", "/autonomous on"]
        );
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn does_not_let_an_unauthenticated_client_claim_an_existing_profileid_and_inherit_its_history() {
    sb_rt::run(async {
        let portal = portal();
        let victim = Person::connect(&portal, OWNER_ID).await;
        let nodes = json!([{ "id": "n1", "task": "owner-secret-request" }]);
        portal.channel.broadcast_raw(
            &json!({
                "type": "monitor:dag_init",
                "payload": { "rootId": "ep-owner", "nodes": nodes },
                "origin": victim.profile_id,
                "timestamp": 1,
            })
            .to_string(),
        );
        victim.ws.sync().await;
        assert_eq!(victim.frames("monitor:dag_init").len(), 1);

        for claim in [
            json!({ "legacyProfileChatId": OWNER_ID }),
            json!({ "profileChatId": OWNER_ID }),
            json!({ "profileId": OWNER_ID, "profileToken": "guessed" }),
        ] {
            let mut init = claim.clone();
            init["type"] = "session_init".into();
            let session = session_with(portal.port, &init).await;

            assert_ne!(session.connected["profileId"], OWNER_ID, "{claim}");
            assert!(!dump(&session.ws).contains("owner-secret"));
            assert_eq!(session.ws.of_type("monitor:dag_init").len(), 0);
            // …and the claim did not overwrite the victim's token either.
            let store = portal.channel.test_identity_store();
            assert!(store.is_owner(Some(OWNER_ID)).unwrap());
        }
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn does_not_hand_one_identitys_chat_to_another_identity_that_reconnects_into_it() {
    sb_rt::run(async {
        let portal = portal();
        let channel = &portal.channel;
        let (owner, guest) = two_identities(&portal).await;

        // An answer produced while the owner's browser is away is buffered for its chat.
        close_socket(channel, &owner.ws, &owner.chat_id).await;
        channel
            .send_markdown(&owner.chat_id, &"owner-secret-final".into(), None)
            .await
            .unwrap();

        // The guest holds the owner's CHAT token but authenticates as itself.
        let claim = |who: &Person| {
            json!({
                "type": "session_init",
                "chatId": owner.chat_id,
                "reconnectToken": owner.reconnect_token,
                "profileId": who.profile_id,
                "profileToken": who.profile_token,
            })
        };
        let thief = session_with(portal.port, &claim(&guest)).await;
        assert_ne!(thief.chat_id, owner.chat_id);
        assert_eq!(thief.connected["profileId"], guest.profile_id.as_str());
        assert!(!dump(&thief.ws).contains("owner-secret-final"));

        // …while the owner's own reconnect into its own chat still gets it back.
        let back = session_with(portal.port, &claim(&owner)).await;
        assert_eq!(back.chat_id, owner.chat_id);
        assert!(dump(&back.ws).contains("owner-secret-final"));
        channel.disconnect().await.unwrap();
    })
    .unwrap();
}

// ─── attachment ownership survives a restart (plan 6.14) ─────────────────────

/// A channel over two databases in a temporary directory.
fn over(dir: &TempDir) -> TestPortal {
    TestPortal::new(Setup {
        options: WebChannelOptions {
            identity_db_path: Some(dir.join("web-identities.db")),
            attachment_db_path: Some(dir.join("web-attachments.db")),
            ..Default::default()
        },
        ..Default::default()
    })
}

#[test]
fn serves_the_owners_own_link_and_refuses_a_second_identity_after_a_restart() {
    sb_rt::run(async {
        let dir = TempDir::new("web-instance-");
        let before = over(&dir);
        let (owner, guest) = two_identities(&before).await;
        let href = deliver(&before.channel, &owner, owner_frame()).await;
        let token = token_of(&href).to_owned();
        assert!(href.contains("?v="));
        guest.ws.sync().await;
        assert_eq!(guest.frames("attachment").len(), 0);
        before.channel.disconnect().await.unwrap();

        // A NEW process on the same databases: the link must mean the same thing.
        let after = over(&dir);
        let by_link = get(after.port, &href, &[]).await;
        assert_eq!(by_link.status, 200);
        assert_eq!(by_link.body, PNG);

        let bare_path = format!("/attachments/{token}");
        let by_headers = get(after.port, &bare_path, &owner.headers()).await;
        assert_eq!(by_headers.status, 200);

        // The guest — whose identity the reopened instance still knows — is refused.
        let bare = get(after.port, &bare_path, &[]).await;
        assert_eq!(bare.status, 403);
        assert!(bare.text().contains(&owner.profile_id));

        let as_guest = get(after.port, &href, &guest.headers()).await;
        assert_eq!(as_guest.status, 403);
        assert!(as_guest.text().contains(&guest.profile_id));
        after.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn refuses_an_attachment_nobody_can_be_shown_to_own_on_a_shared_instance() {
    sb_rt::run(async {
        let dir = TempDir::new("web-instance-");
        let portal = over(&dir);
        let (owner, guest) = two_identities(&portal).await;

        // A chat with no identity: the daemon-side chat of a legacy row.
        let legacy = attachment(AttachmentType::Document, "old.md", None, b"legacy bytes");
        portal
            .channel
            .send_attachment("chat-with-no-identity", legacy)
            .await
            .unwrap();
        let store = portal.channel.test_attachment_store();
        assert_eq!(store.size().unwrap(), 1.0);

        // The frame was buffered for a chat with no socket.
        let frame: Value = portal
            .channel
            .test_pending_delivery("chat-with-no-identity")
            .unwrap()
            .iter()
            .map(|f| serde_json::from_str::<Value>(f).unwrap())
            .find(|f| f["type"] == "attachment")
            .unwrap();
        let href = frame["href"].as_str().unwrap();
        assert!(!href.contains("?v="));

        for (who, headers) in [
            ("nobody", Vec::new()),
            ("the owner", owner.headers().to_vec()),
            ("the guest", guest.headers().to_vec()),
        ] {
            let out = get(portal.port, href, &headers).await;
            assert_eq!(out.status, 403, "{who}");
            assert!(out.text().contains("attachment:read"), "{who}");
        }
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn serves_the_owners_signed_link_on_a_single_identity_instance_and_refuses_the_bare_token() {
    sb_rt::run(async {
        let dir = TempDir::new("web-instance-");
        let portal = over(&dir);
        let solo = Person::connect(&portal, OWNER_ID).await;
        let notes = attachment(AttachmentType::Document, "notes.md", None, b"hello");
        let href = deliver(&portal.channel, &solo, notes).await;
        assert!(href.contains("?v="));
        let bare_path = format!("/attachments/{}", token_of(&href));

        // The link handed to the owning socket: served.
        assert_eq!(get(portal.port, &href, &[]).await.status, 200);
        // The same token with no proof at all: refused, by name.
        let bare = get(portal.port, &bare_path, &[]).await;
        assert_eq!(bare.status, 403);
        assert!(bare.text().contains(&solo.profile_id));
        // …and the owner presenting its pair instead of the signature is served.
        let with_headers = get(portal.port, &bare_path, &solo.headers()).await;
        assert_eq!(with_headers.status, 200);
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

// ─── the ways around the owner check (round 13) ──────────────────────────────

const OWNER_13: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const GUEST_13: &str = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";

async fn round_13(portal: &TestPortal) -> (Person, Person) {
    let owner = Person::connect(portal, OWNER_13).await;
    let guest = Person::connect(portal, GUEST_13).await;
    (owner, guest)
}

fn emitted_type(emitted: &Emitted, kind: &str) -> bool {
    emitted
        .borrow()
        .iter()
        .any(|(name, data)| name == kind && data["type"] == kind)
}

#[test]
fn refuses_instance_control_to_a_socket_that_never_completed_session_init() {
    sb_rt::run(async {
        let portal = portal();
        let owner = Person::connect(&portal, OWNER_13).await;
        let store = portal.channel.test_identity_store();
        assert_eq!(
            store.owner_profile_id().unwrap(),
            Some(owner.profile_id.clone())
        );
        assert_eq!(store.count().unwrap(), 1.0);

        let emitted = emitter(&portal.channel);
        let seen = seen_messages(&portal.channel);

        let stranger = Ws::open(portal.port).await;
        stranger.send(&json!({ "type": "monitor:pause" }));
        stranger.send(
            &json!({ "type": "provider_switch", "provider": "openai", "model": "invented-model" }),
        );
        act(
            &stranger,
            json!({ "type": "autonomous_toggle", "enabled": true }),
        )
        .await;

        assert!(emitted.borrow().is_empty());
        assert!(seen.borrow().is_empty());
        // Still one identity: declining to identify must not be a way to be counted.
        assert_eq!(store.count().unwrap(), 1.0);
        assert!(joined_texts(&stranger).contains("Refused"));

        // The owner still has all three.
        owner.send(json!({ "type": "monitor:pause" })).await;
        assert!(emitted_type(&emitted, "monitor:pause"));
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn refuses_a_frame_that_acts_before_session_init_even_with_no_owner_recorded_yet() {
    sb_rt::run(async {
        let portal = portal();
        let emitted = emitter(&portal.channel);
        task_owner(&portal.channel, None);
        let store = portal.channel.test_identity_store();
        assert_eq!(store.owner_profile_id().unwrap(), None);
        assert_eq!(store.count().unwrap(), 0.0);

        let stranger = Ws::open(portal.port).await;
        stranger.send(&json!({ "type": "monitor:pause" }));
        act(
            &stranger,
            json!({ "type": "monitor:cancel_task", "taskId": "task-1" }),
        )
        .await;

        assert!(emitted.borrow().is_empty());
        assert!(joined_texts(&stranger).contains("session_init"));

        // …and a socket that identifies itself FIRST is served.
        let proper = Ws::open(portal.port).await;
        handshake(&proper, &json!({ "type": "session_init" })).await;
        act(&proper, json!({ "type": "monitor:pause" })).await;
        assert!(emitted_type(&emitted, "monitor:pause"));
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

fn message(text: &str) -> Value {
    json!({ "type": "message", "text": text })
}

#[test]
fn refuses_daemon_stop_typed_before_session_init_even_with_no_owner_recorded() {
    sb_rt::run(async {
        let portal = portal();
        let seen = seen_messages(&portal.channel);
        let store = portal.channel.test_identity_store();
        assert_eq!(store.owner_profile_id().unwrap(), None);

        let stranger = Ws::open(portal.port).await;
        stranger.send(&message("/daemon stop"));
        stranger.send(&message("/autonomous on"));
        act(&stranger, message("/run rm -rf build")).await;

        assert!(seen.borrow().is_empty());
        assert!(joined_texts(&stranger).contains("session_init"));

        // An ordinary request from the same socket still works: the requirement is on the
        // powers, not on talking.
        act(&stranger, message("build me a level")).await;
        assert_eq!(*seen.borrow(), ["build me a level"]);

        // …and a socket that identified itself first may type them.
        let proper = Ws::open(portal.port).await;
        handshake(&proper, &json!({ "type": "session_init" })).await;
        act(&proper, message("/daemon stop")).await;
        assert!(seen.borrow().contains(&"/daemon stop".to_owned()));
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

fn count_of(seen: &Rc<RefCell<Vec<String>>>, text: &str) -> usize {
    seen.borrow().iter().filter(|t| *t == text).count()
}

#[test]
fn refuses_a_guest_cancelling_the_owners_task_through_goal_cancel() {
    sb_rt::run(async {
        let portal = portal();
        let (owner, guest) = round_13(&portal).await;
        let seen = seen_messages(&portal.channel);
        task_owner(&portal.channel, Some(("task-owner", owner.chat_id.clone())));

        guest.say("/goal cancel task-owner").await;
        assert_eq!(count_of(&seen, "/goal cancel task-owner"), 0);
        assert!(guest.text().contains("task-owner"));

        // Reading it is refused too.
        guest.say("/detail task-owner").await;
        guest.say("/status task-owner").await;
        assert_eq!(count_of(&seen, "/detail task-owner"), 0);
        assert_eq!(count_of(&seen, "/status task-owner"), 0);

        // The guest's own goals, lists and bare forms are untouched.
        for text in ["/goal build me a level", "/goal list", "/status"] {
            guest.say(text).await;
        }
        assert_eq!(
            *seen.borrow(),
            ["/goal build me a level", "/goal list", "/status"]
        );

        // …and the owner drives its own task by any of those routes.
        owner.say("/goal cancel task-owner").await;
        assert_eq!(count_of(&seen, "/goal cancel task-owner"), 1);
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn refuses_an_unattributed_settings_write_once_an_owner_is_recorded_even_with_one_identity() {
    sb_rt::run(async {
        let p = proxied().await;
        let owner = Person::connect(&p.portal, OWNER_13).await;
        assert_eq!(p.portal.channel.test_identity_store().count().unwrap(), 1.0);

        let anon = p.write_setup(None, "invented-anon").await;
        assert_eq!(p.forwarded(), 0);
        assert_eq!(anon.status, 403);
        assert!(anon.text().contains("deny:unidentified"));

        // …and the OWNER, presenting the pair the portal now attaches, is served.
        let written = p.write_setup(Some(&owner), "invented-owner").await;
        assert_eq!(p.forwarded(), 1);
        assert_eq!(written.status, 200);
        p.portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn refuses_a_guest_the_privileged_chat_commands_and_lets_the_owner_type_them() {
    sb_rt::run(async {
        let portal = portal();
        let (owner, guest) = round_13(&portal).await;
        assert_eq!(portal.channel.test_identity_store().count().unwrap(), 2.0);
        let seen = seen_messages(&portal.channel);

        let privileged = [
            "/daemon stop",
            "/autonomous on",
            "/model pin openai/invented-model",
            "/routing preset performance",
            "/token 1000000",
            "/persona switch mentor",
            "/vault init /tmp/whatever",
            "/run rm -rf build",
        ];
        for text in privileged {
            guest.say(text).await;
        }
        assert!(seen.borrow().is_empty());
        let refusals = guest.text();
        assert!(refusals.contains(&guest.profile_id));
        assert!(refusals.contains(&owner.profile_id));
        assert_eq!(refusals.matches("Refused:").count(), privileged.len());

        // The guest can still USE the instance.
        let ordinary = [
            "build me a level",
            "/daemon status",
            "/model list",
            "/status",
        ];
        for text in ordinary {
            guest.say(text).await;
        }
        assert_eq!(*seen.borrow(), ordinary);

        // …and the owner types the privileged ones.
        owner.say("/daemon stop").await;
        assert_eq!(count_of(&seen, "/daemon stop"), 1);
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn refuses_a_guest_cancelling_the_owners_task_by_typing_it() {
    sb_rt::run(async {
        let portal = portal();
        let (owner, guest) = round_13(&portal).await;
        let seen = seen_messages(&portal.channel);
        task_owner(&portal.channel, Some(("task-owner", owner.chat_id.clone())));

        guest.say("/cancel task-owner").await;
        assert_eq!(count_of(&seen, "/cancel task-owner"), 0);
        assert!(guest.text().contains("task-owner"));
        assert!(guest.text().contains(&guest.profile_id));

        // The owner cancels its own task by typing, as before.
        owner.say("/cancel task-owner").await;
        assert_eq!(count_of(&seen, "/cancel task-owner"), 1);
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn refuses_a_guest_a_task_whose_owner_cannot_be_resolved_and_lets_the_owner_drive_it() {
    sb_rt::run(async {
        let portal = portal();
        let (owner, guest) = round_13(&portal).await;
        let seen = seen_messages(&portal.channel);
        let emitted = emitter(&portal.channel);
        // What bootstrap's checkpoint-backed resolver answers for a task that has not
        // written a checkpoint yet.
        task_owner(&portal.channel, None);
        let retry = json!({ "type": "monitor:retry_task", "taskId": "task-fresh" });

        guest.say("/goal cancel task-fresh").await;
        guest.say("/cancel task-fresh").await;
        assert!(seen.borrow().is_empty());
        assert!(guest.text().contains("task-fresh"));

        guest.send(retry.clone()).await;
        assert!(emitted.borrow().is_empty());

        // The instance owner drives it by every one of those routes.
        owner.say("/goal cancel task-fresh").await;
        assert_eq!(count_of(&seen, "/goal cancel task-fresh"), 1);
        owner.send(retry).await;
        assert!(
            emitted
                .borrow()
                .iter()
                .any(|(name, data)| name == "monitor:retry_task" && data["taskId"] == "task-fresh")
        );
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn keeps_a_resolvable_task_working_for_the_identity_that_owns_it() {
    sb_rt::run(async {
        let portal = portal();
        let (owner, guest) = round_13(&portal).await;
        let seen = seen_messages(&portal.channel);
        // The checkpoint names the GUEST's chat.
        task_owner(&portal.channel, Some(("task-guest", guest.chat_id.clone())));

        guest.say("/cancel task-guest").await;
        assert_eq!(count_of(&seen, "/cancel task-guest"), 1);

        owner.say("/cancel task-guest").await;
        assert_eq!(count_of(&seen, "/cancel task-guest"), 1);
        assert!(owner.text().contains("task-guest"));
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[test]
fn does_not_let_another_identity_reclaim_a_live_chat_whose_binding_was_evicted() {
    sb_rt::run(async {
        let portal = portal();
        let channel = &portal.channel;
        let (owner, guest) = round_13(&portal).await;

        // 500 newer chats, each recording its own binding — the owner's is pushed out. They
        // all come from one test address, so lift the per-address issuance limit (CHN-19).
        channel.test_set_identity_issue_limiter(IdentityIssueLimiter::new(1_000.0, 600_000.0));
        for _ in 0..500 {
            let filler = session_with(portal.port, &json!({ "type": "session_init" })).await;
            filler.ws.destroy();
        }
        assert_eq!(channel.test_profile_by_chat(&owner.chat_id), None);
        // The owner's session is still very much alive.
        assert!(channel.test_has_client(&owner.chat_id));

        // The guest, holding the owner's chat id and reconnect token, tries to take it.
        let claim = |who: &Person| {
            json!({
                "type": "session_init",
                "profileId": who.profile_id,
                "profileToken": who.profile_token,
                "chatId": owner.chat_id,
                "reconnectToken": owner.reconnect_token,
            })
        };
        let thief = session_with(portal.port, &claim(&guest)).await;
        assert_ne!(thief.chat_id, owner.chat_id);
        assert_eq!(thief.connected["profileId"], guest.profile_id.as_str());
        // The owner keeps its chat and its socket.
        owner.ws.sync().await;
        assert_eq!(owner.ws.close_frame(), None);
        assert_eq!(
            channel.test_client_profile(&owner.chat_id),
            Some(owner.profile_id.clone())
        );

        // …and the owner's OWN reconnect still works.
        let again = session_with(portal.port, &claim(&owner)).await;
        assert_eq!(again.chat_id, owner.chat_id);
        channel.disconnect().await.unwrap();
    })
    .unwrap();
}
