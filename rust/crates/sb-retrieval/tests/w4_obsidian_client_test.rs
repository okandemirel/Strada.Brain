//! `obsidian-client.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod w4;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_js::JsString;
use sb_js::uri::encode_uri_component;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_retrieval::vault::obsidian_client::{
    ObsidianAgent, ObsidianApiClient, ObsidianApiConfig, ObsidianTransport,
};
use sb_rt::{Task, run, sleep, start};
use sb_security::security::browser_security::FetchBody;
use w4::vaults::Folder;

#[derive(Clone)]
struct Sent {
    url: String,
    method: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
    signal: bool,
}

impl Sent {
    fn header(&self, name: &str) -> Option<&str> {
        let found = self.headers.iter().find(|(k, _)| k == name);
        found.map(|(_, v)| v.as_str())
    }
}

/// A body that comes in one chunk.
struct Once(RefCell<Option<Vec<u8>>>);

impl BodyStream for Once {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        let chunk = Task::pending();
        chunk.settle(Ok(self.0.borrow_mut().take()));
        chunk
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        let done = Task::pending();
        done.settle(Ok(()));
        done
    }
}

/// Records what it is sent. Answers 204, or the status it is given; or never, until aborted.
#[derive(Default)]
struct Recording {
    sent: RefCell<Vec<Sent>>,
    status: Cell<Option<u16>>,
    silent: Cell<bool>,
    /// Answered with 200 and this body.
    json: RefCell<Option<&'static str>>,
}

impl Fetch for Recording {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        self.sent.borrow_mut().push(Sent {
            url: url.to_owned(),
            method: init.method.unwrap_or_default(),
            headers: init.headers,
            body: init.body.map(|b| match b {
                FetchBody::Text(text) => text,
                _ => panic!("a body that is not text"),
            }),
            signal: init.signal.is_some(),
        });
        let answer = Task::pending();
        if self.silent.get() {
            let aborted = answer.clone();
            init.signal.expect("a signal").add_listener(move |_| {
                aborted.settle(Err(Thrown::named("TimeoutError", "timed out")));
                Ok(())
            });
        } else if let Some(json) = *self.json.borrow() {
            let body = Once(RefCell::new(Some(json.as_bytes().to_vec())));
            let body: Rc<dyn BodyStream> = Rc::new(body);
            answer.settle(Ok(Response::new(200.0, Headers::new(), Some(body))));
        } else {
            let status = f64::from(self.status.get().unwrap_or(204));
            answer.settle(Ok(Response::new(status, Headers::new(), None)));
        }
        answer
    }
}

#[derive(Default)]
struct Agent {
    requests: Rc<Recording>,
    closed: Cell<bool>,
}

impl Fetch for Agent {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        self.requests.fetch(url, init)
    }
}

impl ObsidianAgent for Agent {
    fn close(&self) -> Task<()> {
        self.closed.set(true);
        let done = Task::pending();
        done.settle(());
        done
    }
}

#[derive(Default)]
struct Transport {
    global: Rc<Recording>,
    agents: RefCell<Vec<(Vec<u8>, Rc<Agent>)>>,
}

impl ObsidianTransport for Transport {
    fn global(&self) -> Rc<dyn Fetch> {
        self.global.clone()
    }

    fn agent(&self, ca: &[u8]) -> Rc<dyn ObsidianAgent> {
        let agent = Rc::new(Agent::default());
        self.agents.borrow_mut().push((ca.to_vec(), agent.clone()));
        agent
    }
}

fn client(transport: &Transport, url: &str) -> ObsidianApiClient {
    let config = ObsidianApiConfig {
        api_url: url.to_owned(),
        api_key: "k".to_owned(),
        ..ObsidianApiConfig::default()
    };
    ObsidianApiClient::new(config, transport)
}

/// Runs `calls` against a recording API and gives what was sent.
fn sent(calls: impl AsyncFnOnce(ObsidianApiClient) + 'static) -> Vec<Sent> {
    run(async move {
        let transport = Transport::default();
        calls(client(&transport, "https://localhost:27124")).await;
        transport.global.sent.take()
    })
    .unwrap()
}

fn text(s: &str) -> JsString {
    JsString::from(s)
}

const MD: &str = "# Title\nHello [[Link]] and a \"quote\"\n";

#[test]
fn put_note_sends_raw_markdown_verbatim_with_a_markdown_content_type() {
    let sent = sent(async |c| {
        c.put_note("Notes/My Note.md".to_owned(), text(MD))
            .await
            .unwrap();
    });
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].body.as_deref(), Some(MD));
    assert_eq!(sent[0].header("Content-Type"), Some("text/markdown"));
}

#[test]
fn append_to_heading_sends_raw_markdown_with_content_type_and_target_headers() {
    let sent = sent(async |c| {
        c.append_to_heading(
            "Daily/2026-05-30.md".to_owned(),
            text("Log"),
            text("- item [[x]]"),
        )
        .await
        .unwrap();
    });
    assert_eq!(sent[0].body.as_deref(), Some("- item [[x]]"));
    assert_eq!(sent[0].header("Content-Type"), Some("text/markdown"));
    assert_eq!(sent[0].header("Target-Type"), Some("heading"));
    assert_eq!(sent[0].header("Target"), Some("Log"));
}

#[test]
fn append_to_heading_is_a_1x_header_targeted_patch_append() {
    let sent = sent(async |c| {
        c.append_to_heading(
            "Daily/2026-05-30.md".to_owned(),
            text("Log"),
            text("- item"),
        )
        .await
        .unwrap();
    });
    assert_eq!(
        sent[0].url,
        "https://localhost:27124/vault/Daily/2026-05-30.md"
    );
    assert_eq!(sent[0].method, "PATCH");
    assert_eq!(sent[0].header("Markdown-Patch-Version"), Some("1"));
    assert_eq!(sent[0].header("Operation"), Some("append"));
}

#[test]
fn append_to_heading_names_the_heading_by_its_text() {
    let sent = sent(async |c| {
        for heading in ["## Notes", "# 2026-10-11 :: ## G\u{fc}nl\u{fc}k"] {
            c.clone()
                .append_to_heading("a.md".to_owned(), text(heading), text("x"))
                .await
                .unwrap();
        }
    });
    let targets: Vec<_> = sent.iter().map(|s| s.header("Target").unwrap()).collect();
    let nested = encode_uri_component(&text("2026-10-11::G\u{fc}nl\u{fc}k")).unwrap();
    assert_eq!(targets, ["Notes", nested.as_str()]);
}

#[test]
fn append_to_heading_resolves_when_the_plugin_answers_200_with_the_note_as_text() {
    run(async {
        let transport = Transport::default();
        transport.global.status.set(Some(200));
        // The body is empty here, which is no JSON either.
        client(&transport, "https://localhost:27124")
            .append_to_heading("a.md".to_owned(), text("Log"), text("- item"))
            .await
            .unwrap();
    })
    .unwrap();
}

#[test]
fn append_note_posts_the_raw_markdown_with_no_target() {
    let sent = sent(async |c| {
        c.append_note(
            "Daily/2026-10-11.md".to_owned(),
            text("- fixed the spawner\n"),
        )
        .await
        .unwrap();
    });
    assert_eq!(
        sent[0].url,
        "https://localhost:27124/vault/Daily/2026-10-11.md"
    );
    assert_eq!(sent[0].method, "POST");
    assert_eq!(sent[0].body.as_deref(), Some("- fixed the spawner\n"));
    assert_eq!(sent[0].header("Content-Type"), Some("text/markdown"));
    assert_eq!(sent[0].header("Target-Type"), None);
}

const BELOW: &str = "Daily/Week 41/Notes #1?.md";

fn assert_segments(sent: &[Sent]) {
    assert_eq!(
        sent[0].url,
        "https://localhost:27124/vault/Daily/Week%2041/Notes%20%231%3F.md"
    );
}

#[test]
fn put_note_sends_a_note_below_the_root_with_its_folders_as_path_segments() {
    assert_segments(&sent(async |c| {
        c.put_note(BELOW.to_owned(), text("x")).await.unwrap();
    }));
}

#[test]
fn append_note_sends_a_note_below_the_root_with_its_folders_as_path_segments() {
    assert_segments(&sent(async |c| {
        c.append_note(BELOW.to_owned(), text("x")).await.unwrap();
    }));
}

#[test]
fn append_to_heading_sends_a_note_below_the_root_with_its_folders_as_path_segments() {
    assert_segments(&sent(async |c| {
        c.append_to_heading(BELOW.to_owned(), text("Log"), text("x"))
            .await
            .unwrap();
    }));
}

fn refuses(path: &'static str) {
    let sent = sent(async move |c| {
        let error = c.put_note(path.to_owned(), text("x")).await.unwrap_err();
        assert!(error.message.contains("dot segment"));
    });
    assert!(sent.is_empty());
}

#[test]
fn refuses_a_leading_parent_segment() {
    refuses("../secrets.md");
}

#[test]
fn refuses_parent_segments_below_a_folder() {
    refuses("Daily/../../x.md");
}

#[test]
fn refuses_a_current_folder_segment() {
    refuses("Daily/./x.md");
}

#[test]
fn refuses_a_lone_dot() {
    refuses(".");
}

#[test]
fn a_request_without_a_body_keeps_the_json_content_type() {
    let sent = sent(async |c| {
        assert!(c.health_check().await);
    });
    assert_eq!(sent[0].body, None);
    assert_eq!(sent[0].header("Content-Type"), Some("application/json"));
}

#[test]
fn trusts_the_cert_path_certificate_through_a_client_scoped_agent() {
    let folder = Folder::new();
    folder.write(
        "obsidian.crt",
        "-----BEGIN CERTIFICATE-----\nplugin-cert\n-----END CERTIFICATE-----\n",
    );
    run(async move {
        let transport = Transport::default();
        let config = ObsidianApiConfig {
            api_url: "https://127.0.0.1:27124".to_owned(),
            api_key: "k".to_owned(),
            cert_path: Some(folder.path("obsidian.crt")),
            ..ObsidianApiConfig::default()
        };
        let client = ObsidianApiClient::new(config, &transport);
        assert!(client.clone().health_check().await);
        let agent = transport.agents.borrow()[0].1.clone();
        *agent.requests.json.borrow_mut() = Some("[\"a.md\"]");
        let found = client.clone().search(text("a")).await.unwrap();
        assert_eq!(sb_js::json::stringify(&found).unwrap(), "[\"a.md\"]");

        let agents = transport.agents.take();
        assert_eq!(agents.len(), 1);
        assert!(String::from_utf8_lossy(&agents[0].0).contains("plugin-cert"));
        let sent = agents[0].1.requests.sent.take();
        assert_eq!(sent.len(), 2);
        assert!(sent.iter().all(|s| s.signal));
        assert!(transport.global.sent.borrow().is_empty());
        client.close().await;
        assert!(agents[0].1.closed.get());
    })
    .unwrap();
}

#[test]
fn gives_up_on_a_server_that_never_answers() {
    run(async {
        let transport = Transport::default();
        transport.global.silent.set(true);
        let config = ObsidianApiConfig {
            api_url: "http://127.0.0.1:27123".to_owned(),
            api_key: "k".to_owned(),
            request_timeout_ms: Some(50.0),
            ..ObsidianApiConfig::default()
        };
        let client = ObsidianApiClient::new(config, &transport);
        let asked = start(client.clone().put_note("a.md".to_owned(), text("x")));
        sleep(2000.0).await;
        assert!(asked.is_settled(), "hung");
        assert!(asked.await.is_err());
        assert!(!client.health_check().await);
    })
    .unwrap();
}
