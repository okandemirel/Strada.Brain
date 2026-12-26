//! The connections each client makes around a request that fails or is given up, and where the
//! next one goes: the cases of `fixtures/sb-net/F1-DIFF/record-spare.ts`, recorded from the
//! original's two `fetch`es.

#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener};
use std::sync::{Arc, Mutex};

use sb_js::json::{self, Object, Value};
use sb_js::whatwg_url::parse_url;
use sb_net::net::{Client, Fetch, RequestInit, Response, SocketTransport, TlsTrust};
use sb_rt::{AbortSignal, sleep};
use sb_security::security::browser_security::{
    FetchBody, FetchRequest, PinnedLookup, PinnedTransport, ResolvedAddress, ResolvedTarget,
};

type Seen = Arc<Mutex<Vec<String>>>;

/// The recorder's server: what each connection sent, in the order they were accepted.
fn serve() -> (u16, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Seen::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let mut socket = socket.unwrap();
            let log = log.clone();
            let at = {
                let mut log = log.lock().unwrap();
                log.push(String::new());
                log.len() - 1
            };
            std::thread::spawn(move || {
                let mut data = [0_u8; 4096];
                while let Ok(n @ 1..) = socket.read(&mut data) {
                    let text = String::from_utf8_lossy(&data[..n]).into_owned();
                    let line = text.split("\r\n").next().unwrap_or_default();
                    let after = line.starts_with("GET /after");
                    log.lock().unwrap()[at].push_str(if after {
                        "GET /after;"
                    } else {
                        "part of the first;"
                    });
                    let ok = |length: u32, body: &str| {
                        format!("HTTP/1.1 200 OK\r\ncontent-length: {length}\r\n\r\n{body}")
                    };
                    let reply = |text: String| (&socket).write_all(text.as_bytes());
                    if line.contains(" /hang-up ") {
                        let _ = socket.shutdown(Shutdown::Both);
                    } else if line.contains(" /garbage ") {
                        let _ = reply("garbage\r\n\r\n".to_owned());
                    } else if line.contains(" /half ") {
                        let _ = reply(ok(9, "abc"));
                        let _ = socket.shutdown(Shutdown::Write);
                    } else if line.contains(" /stall ") {
                        let _ = reply(ok(9, "abc"));
                    } else if line.contains(" /whole ") {
                        let _ = reply(ok(3, "abc"));
                    } else if after {
                        let _ = reply(ok(2, "ok"));
                    }
                }
            });
        }
    });
    (port, seen)
}

struct Sent {
    method: String,
    path: String,
    stated: Option<String>,
    body: Option<Vec<u8>>,
}

#[test]
fn the_pinned_client_connects_anew_after_it_destroys_a_connection() {
    let cases = json::parse(include_str!("../../../fixtures/sb-net/F1-DIFF/spare.json")).unwrap();
    let mut failures = Vec::new();
    for case in cases.as_array().unwrap() {
        let text = |key| {
            case.get(key)
                .and_then(Value::as_str)
                .map(|s| s.to_string_lossy())
        };
        let (client, then) = (text("client").unwrap(), text("then").unwrap());
        let first = Sent {
            method: text("method").unwrap(),
            path: text("path").unwrap(),
            stated: text("stated"),
            body: text("body").map(String::into_bytes),
        };
        let second = Sent {
            method: "GET".to_owned(),
            path: "/after".to_owned(),
            stated: None,
            body: None,
        };
        let (port, seen) = serve();
        let pinned = client == "pinned";
        let log = seen.clone();
        let open = sb_rt::run(async move {
            let transport = SocketTransport::new(TlsTrust::default());
            let dispatcher = transport.agent(PinnedLookup::new(&ResolvedTarget {
                url: parse_url("http://pinned.test/", None).unwrap(),
                hostname: "pinned.test".to_owned(),
                addresses: vec![ResolvedAddress {
                    address: "127.0.0.1".to_owned(),
                    family: 4,
                }],
            }));
            let global = Client::global();
            let mut open = Vec::new();
            for sent in [first, second] {
                let host = if pinned { "pinned.test" } else { "127.0.0.1" };
                let url = format!("http://{host}:{port}{}", sent.path);
                let signal = Some(AbortSignal::timeout(200.0).unwrap());
                let after = sent.path == "/after";
                let response: Option<Response> = if pinned {
                    let mut headers = Object::new();
                    if let Some(stated) = &sent.stated {
                        headers.insert("content-length", stated.as_str());
                    }
                    let request = FetchRequest {
                        signal,
                        method: sent.method,
                        headers,
                        body: sent.body.map(|body| FetchBody::Bytes(body.into())),
                        redirect: "follow",
                        dispatcher: dispatcher.clone(),
                    };
                    let got = transport.fetch(&url, request).await.ok();
                    got.and_then(|got| got.source)
                        .and_then(|source| source.downcast::<Response>().ok())
                        .map(|response| Response::clone(&response))
                } else {
                    let init = RequestInit {
                        method: Some(sent.method),
                        headers: sent
                            .stated
                            .map(|stated| ("content-length".to_owned(), stated))
                            .into_iter()
                            .collect(),
                        body: sent.body.map(|body| FetchBody::Bytes(body.into())),
                        signal,
                        ..RequestInit::default()
                    };
                    global.fetch(&url, init).await.ok()
                };
                if let Some(response) = response {
                    match &response.body {
                        Some(body) if then == "cancel" && !after => {
                            body.cancel().await.unwrap();
                        }
                        _ => drop(response.text().await),
                    }
                }
                sleep(100.0).await;
                open.push(Value::Number(log.lock().unwrap().len() as f64));
            }
            dispatcher.destroy().await.unwrap();
            open
        })
        .unwrap();
        let connections: Vec<Value> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|said| said.as_str().into())
            .collect();
        let got = (Value::Array(open), Value::Array(connections));
        let wanted = (
            case.get("open").unwrap().clone(),
            case.get("connections").unwrap().clone(),
        );
        if got != wanted {
            failures.push(format!(
                "{client} {:?} {:?} {:?}: {got:?}, not {wanted:?}",
                text("method"),
                text("stated"),
                text("path")
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
