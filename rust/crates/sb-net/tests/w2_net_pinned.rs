//! `PinnedTransport` over sockets, against local servers: the connection goes to the address
//! that was checked and nowhere else, and TLS still checks the host name.
//!
//! `ipv6_loopback_is_dialled_as_pinned` needs `::1` and returns early where there is none.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::Object;
use sb_js::whatwg_url::parse_url;
use sb_net::net::{Response, SocketTransport, TlsTrust};
use sb_rt::run;
use sb_security::security::browser_security::{
    DispatchAgent, FetchRequest, FetchResponse, PinnedLookup, PinnedTransport, ResolvedAddress,
    ResolvedTarget,
};
use support::{Certificates, Reply, Server, Servers};

fn ok_reply() -> Reply {
    Reply {
        send: Some(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok".to_vec()),
        close: false,
    }
}

fn servers(certificates: &Certificates, kind: &str) -> Servers {
    Servers::start(
        certificates,
        vec![(
            "A".to_owned(),
            Server {
                kind: kind.to_owned(),
                secure: false,
                replies: vec![ok_reply(), ok_reply()],
            },
        )],
    )
}

/// An agent for `hostname`, pinned to `address`.
fn agent(transport: &SocketTransport, hostname: &str, address: &str) -> Rc<dyn DispatchAgent> {
    let family = if address.contains(':') { 6 } else { 4 };
    transport.agent(PinnedLookup::new(&ResolvedTarget {
        url: parse_url(&format!("https://{hostname}/"), None).unwrap(),
        hostname: hostname.to_owned(),
        addresses: vec![ResolvedAddress {
            address: address.to_owned(),
            family,
        }],
    }))
}

async fn get(
    transport: &SocketTransport,
    dispatcher: Rc<dyn DispatchAgent>,
    url: String,
) -> Result<FetchResponse, AppError> {
    let request = FetchRequest {
        signal: None,
        method: "GET".to_owned(),
        headers: Object::new(),
        body: None,
        redirect: "manual",
        dispatcher,
    };
    transport.fetch(&url, request).await
}

async fn body(response: FetchResponse) -> String {
    let source = response.source.unwrap().downcast::<Response>().unwrap();
    source.text().await.unwrap()
}

fn trusting(certificates: &Certificates) -> Rc<SocketTransport> {
    Rc::new(SocketTransport::new(TlsTrust {
        extra_roots: vec![certificates.root.clone()],
        ..TlsTrust::default()
    }))
}

fn requests(seen: &[(String, u32, Vec<u8>)]) -> Vec<String> {
    seen.iter()
        .map(|(_, _, bytes)| String::from_utf8_lossy(bytes).into_owned())
        .collect()
}

/// `sink.test` resolves nowhere: only the pinned answer can reach the server.
#[test]
fn the_connection_goes_to_the_vetted_address_without_a_second_lookup() {
    let certificates = Certificates::new();
    let server = servers(&certificates, "http");
    let port = server.port("A");
    let transport = trusting(&certificates);
    run(async move {
        let dispatcher = agent(&transport, "sink.test", "127.0.0.1");
        let response = get(&transport, dispatcher, format!("http://sink.test:{port}/a"))
            .await
            .unwrap();
        assert_eq!(body(response).await, "ok");
    })
    .unwrap();
    let seen = requests(&server.stop());
    assert!(seen[0].starts_with(&format!("GET /a HTTP/1.1\r\nhost: sink.test:{port}\r\n")));
}

#[test]
fn tls_checks_the_host_name_and_not_the_pinned_address() {
    let certificates = Certificates::new();
    // Good for `sink.test`, and for `127.0.0.1`, which is where the second server is dialled.
    let right = servers(&certificates, "https");
    let wrong = servers(&certificates, "wrong-name");
    let (right_port, wrong_port) = (right.port("A"), wrong.port("A"));
    let transport = trusting(&certificates);
    run(async move {
        let dispatcher = agent(&transport, "sink.test", "127.0.0.1");
        let response = get(
            &transport,
            dispatcher.clone(),
            format!("https://sink.test:{right_port}/"),
        )
        .await
        .unwrap();
        assert_eq!(body(response).await, "ok");

        let refused = get(
            &transport,
            dispatcher,
            format!("https://sink.test:{wrong_port}/"),
        )
        .await;
        assert_eq!(refused.err().unwrap().message, "fetch failed");
    })
    .unwrap();
    assert_eq!(requests(&right.stop()).len(), 1);
    assert_eq!(requests(&wrong.stop()).len(), 0);
}

#[test]
fn a_certificate_from_an_unknown_root_is_refused() {
    let certificates = Certificates::new();
    let server = servers(&certificates, "https");
    let port = server.port("A");
    run(async move {
        let transport = SocketTransport::new(TlsTrust::default());
        let dispatcher = agent(&transport, "sink.test", "127.0.0.1");
        let refused = get(&transport, dispatcher, format!("https://sink.test:{port}/")).await;
        assert_eq!(refused.err().unwrap().message, "fetch failed");
    })
    .unwrap();
    assert!(server.stop().is_empty());
}

#[test]
fn an_agent_refuses_a_host_it_was_not_made_for() {
    let certificates = Certificates::new();
    let server = servers(&certificates, "http");
    let port = server.port("A");
    let transport = trusting(&certificates);
    run(async move {
        let dispatcher = agent(&transport, "sink.test", "127.0.0.1");
        // `localhost` resolves, to the very address: the agent still does not answer for it.
        for url in [
            format!("http://localhost:{port}/"),
            format!("http://other.test:{port}/"),
        ] {
            let refused = get(&transport, dispatcher.clone(), url).await;
            assert_eq!(refused.err().unwrap().message, "fetch failed");
        }
    })
    .unwrap();
    assert!(server.stop().is_empty());
}

#[test]
fn a_closed_or_destroyed_agent_sends_nothing() {
    let certificates = Certificates::new();
    let server = servers(&certificates, "http");
    let port = server.port("A");
    let transport = trusting(&certificates);
    run(async move {
        let url = format!("http://sink.test:{port}/");
        let closed = agent(&transport, "sink.test", "127.0.0.1");
        closed.close().await.unwrap();
        assert!(get(&transport, closed, url.clone()).await.is_err());
        let destroyed = agent(&transport, "sink.test", "127.0.0.1");
        destroyed.destroy().await.unwrap();
        assert!(get(&transport, destroyed, url.clone()).await.is_err());
        // An agent of another transport is none of this one's.
        let other = trusting(&Certificates::new());
        let foreign = agent(&other, "sink.test", "127.0.0.1");
        assert!(get(&transport, foreign, url).await.is_err());
    })
    .unwrap();
    assert!(server.stop().is_empty());
}

#[test]
fn ipv6_loopback_is_dialled_as_pinned() {
    // A machine without IPv6 has nothing to dial.
    let Ok(listener) = std::net::TcpListener::bind("[::1]:0") else {
        eprintln!("skipped: no ::1 on this machine");
        return;
    };
    let port = listener.local_addr().unwrap().port();
    let thread = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut socket, _) = listener.accept().unwrap();
        let mut head = [0; 1024];
        let read = socket.read(&mut head).unwrap();
        socket
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nv6")
            .unwrap();
        String::from_utf8_lossy(&head[..read]).into_owned()
    });
    run(async move {
        let transport = SocketTransport::new(TlsTrust::default());
        let dispatcher = agent(&transport, "sink.test", "::1");
        let response = get(&transport, dispatcher, format!("http://sink.test:{port}/"))
            .await
            .unwrap();
        assert_eq!(body(response).await, "v6");
    })
    .unwrap();
    assert!(thread.join().unwrap().contains("host: sink.test:"));
}
