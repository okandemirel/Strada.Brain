//! `Client::agent_with_ca`, against local TLS servers: the given certificates are all that is
//! trusted, a server's own certificate may be one of them, and the host name still counts.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use sb_net::net::{Client, Fetch, RequestInit};
use sb_rt::run;
use support::{Certificates, Reply, Server, Servers};

/// A self-signed certificate marked as an authority, as the Obsidian plugin makes one.
fn self_signed(name: &str) -> ((rustls_pki_types::CertificateDer<'static>, Vec<u8>), String) {
    let mut params = rcgen::CertificateParams::new(vec![name.to_owned()]).unwrap();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = params.self_signed(&key).unwrap();
    ((cert.der().clone(), key.serialize_der()), cert.pem())
}

fn status(port: u16, trusted: &str) -> Result<f64, String> {
    let url = format!("https://127.0.0.1:{port}/");
    let trusted = trusted.to_owned();
    run(async move {
        let client = Client::agent_with_ca(trusted.as_bytes());
        let outcome = client.fetch(&url, RequestInit::default()).await;
        outcome.map(|r| r.status).map_err(|e| format!("{e:?}"))
    })
    .unwrap()
}

fn refused(outcome: Result<f64, String>) {
    let error = outcome.unwrap_err();
    assert!(error.contains("fetch failed"), "{error}");
}

#[test]
fn only_the_given_certificate_is_trusted_and_the_name_still_counts() {
    let (own, own_pem) = self_signed("127.0.0.1");
    let (elsewhere, elsewhere_pem) = self_signed("wrong.test");
    let mut certificates = Certificates::new();
    certificates.sink = own;
    certificates.wrong = elsewhere;
    let server = |kind: &str| {
        let reply = Reply {
            send: Some(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok".to_vec()),
            close: false,
        };
        let server = Server {
            kind: kind.to_owned(),
            secure: false,
            replies: vec![reply],
        };
        Servers::start(&certificates, vec![("A".to_owned(), server)])
    };
    let (right, wrong) = (server("https"), server("wrong-name"));

    assert_eq!(status(right.port("A"), &own_pem), Ok(200.0));
    refused(status(right.port("A"), &elsewhere_pem));
    refused(status(right.port("A"), "not a certificate"));
    // Its own certificate, pinned, but for another name.
    refused(status(wrong.port("A"), &elsewhere_pem));
    right.stop();
    wrong.stop();
}
