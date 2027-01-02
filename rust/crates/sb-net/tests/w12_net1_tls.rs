//! What a refused or failed TLS connection is called, as Node says it: every case of
//! `fixtures/sb-net/W12-NET1/tls.json` against a server of the same kind, for `fetch`, the pinned
//! client and an `https.request`.

#![allow(clippy::unwrap_used, clippy::panic)]

mod w12_net1;

use std::task::ready;

use sb_js::json::Value;
use sb_js::whatwg_url::parse_url;
use sb_net::common::env_proxy::env_proxy_agent;
use sb_net::net::{
    Client, Fetch as _, RequestInit, SocketTransport, Thrown, TlsTrust, request_fault,
};
use sb_rt::run;
use sb_security::security::browser_security::{
    FetchRequest, PinnedLookup, PinnedTransport as _, ResolvedAddress, ResolvedTarget,
};
use w12_net1::{Certificates, fixture, server_of, text};

/// OpenSSL's thread id is not a thing to compare.
fn stable(message: &str) -> String {
    message.replace("0000000000000000:error:", "{thread}:error:")
}

/// `status`, or the code and message of what failed.
fn recorded(said: &Value) -> String {
    let Some(error) = said.get("error") else {
        return "200".to_owned();
    };
    let error = error.get("cause").unwrap_or(error);
    format!(
        "{}: {}",
        text(error, "code").unwrap_or_default(),
        text(error, "message").unwrap()
    )
}

async fn fetch(trust: TlsTrust, url: &str) -> String {
    match Client::global_with(trust, None)
        .fetch(url, RequestInit::default())
        .await
    {
        Ok(response) => response.status.to_string(),
        Err(Thrown::Error(failed)) => {
            let cause = failed.cause.unwrap();
            format!(
                "{}: {}",
                cause.code().unwrap_or_default(),
                stable(&cause.to_string())
            )
        }
        Err(other) => panic!("{other}"),
    }
}

async fn pinned(trust: TlsTrust, url: &str) -> String {
    let transport = SocketTransport::new(trust);
    let dispatcher = transport.agent(PinnedLookup::new(&ResolvedTarget {
        url: parse_url(url, None).unwrap(),
        hostname: "localhost".to_owned(),
        addresses: vec![ResolvedAddress {
            address: "127.0.0.1".to_owned(),
            family: 4,
        }],
    }));
    let request = FetchRequest {
        signal: None,
        method: "GET".to_owned(),
        headers: sb_js::json::Object::new(),
        body: None,
        redirect: "manual",
        dispatcher,
    };
    match transport.fetch(url, request).await {
        Ok(response) => response.status.to_string(),
        Err(error) => error.message,
    }
}

/// An `https.request` through the environment's agent, which connects directly to a host
/// `NO_PROXY` names: TLS, then the request written and its answer read.
async fn request(trust: TlsTrust, port: u16) -> String {
    let agent = env_proxy_agent(&|name| match name {
        "HTTPS_PROXY" => Some("http://127.0.0.1:9".to_owned()),
        "NO_PROXY" => Some("localhost".to_owned()),
        _ => None,
    })
    .unwrap();
    let socket = match agent
        .connect("localhost".to_owned(), port, None, trust)
        .await
    {
        Ok(socket) => socket,
        Err(error) => {
            return format!(
                "{}: {}",
                error.code().unwrap_or_default(),
                stable(&error.to_string())
            );
        }
    };
    let read = std::future::poll_fn(move |context| {
        let mut socket = socket.borrow_mut();
        let sent = std::pin::Pin::new(&mut **socket)
            .poll_write(context, b"GET / HTTP/1.1\r\nhost: localhost\r\n\r\n");
        ready!(sent)?;
        ready!(std::pin::Pin::new(&mut **socket).poll_flush(context))?;
        let mut bytes = [0_u8; 512];
        let mut answer = tokio::io::ReadBuf::new(&mut bytes);
        std::pin::Pin::new(&mut **socket)
            .poll_read(context, &mut answer)
            .map_ok(|()| !answer.filled().is_empty())
    })
    .await;
    match read {
        Err(error) => {
            let (message, code) = request_fault(&error, "localhost", false).unwrap();
            format!("{code}: {}", stable(&message))
        }
        Ok(_) => "200".to_owned(),
    }
}

#[test]
fn every_failure_is_named_as_node_names_it() {
    let fixture = fixture();
    let certificates = Certificates::new();
    let trust = TlsTrust {
        extra_roots: certificates.trusted.clone(),
    };
    let mut wrong = Vec::new();
    let cases = fixture.get("cases").and_then(Value::as_array).unwrap();
    for case in cases {
        let (name, port) = server_of(case, &fixture, &certificates);
        let url = format!("https://localhost:{port}/");
        let said = |client| case.get(client).unwrap();
        let (got_fetch, got_pinned, got_request) = run({
            let (trust, url) = (trust.clone(), url.clone());
            async move {
                (
                    fetch(trust.clone(), &url).await,
                    pinned(trust.clone(), &url).await,
                    request(trust.clone(), port).await,
                )
            }
        })
        .unwrap();
        // The two differences of the record: no `h2` is offered, and the pinned client's errors
        // have no cause.
        let want_fetch = if name == "h2 only" {
            recorded(said("pinned"))
        } else {
            recorded(said("fetch"))
        };
        let want_pinned = match said("pinned").get("error") {
            Some(error) => text(error, "message").unwrap(),
            None => "200".to_owned(),
        };
        let want_pinned = if name == "h2 only" {
            "fetch failed".to_owned()
        } else {
            want_pinned
        };
        let want_request = if name == "h2 only" {
            None
        } else {
            Some(recorded(said("request")))
        };
        if got_fetch != want_fetch {
            wrong.push(format!(
                "{name} fetch\n  want {want_fetch:?}\n  got  {got_fetch:?}"
            ));
        }
        if got_pinned != want_pinned {
            wrong.push(format!(
                "{name} pinned\n  want {want_pinned:?}\n  got  {got_pinned:?}"
            ));
        }
        if let Some(want) = want_request.filter(|want| *want != got_request) {
            wrong.push(format!(
                "{name} request\n  want {want:?}\n  got  {got_request:?}"
            ));
        }
    }
    assert!(cases.len() > 60, "{}", cases.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
