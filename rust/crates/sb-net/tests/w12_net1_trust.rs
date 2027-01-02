//! The name a certificate is checked against, and the chains that end in `NODE_EXTRA_CA_CERTS`:
//! every case of `fixtures/sb-net/W12-NET1/trust.json` against a server of the same kind.

#![allow(clippy::unwrap_used, clippy::panic)]

mod w12_net1;

use std::collections::HashMap;
use std::sync::Arc;

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, SanType,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sb_js::json::{self, Value};
use sb_js::whatwg_url::parse_url;
use sb_net::net::{Client, Fetch as _, RequestInit, SocketTransport, Thrown, TlsTrust};
use sb_rt::run;
use sb_security::security::browser_security::{
    FetchRequest, PinnedLookup, PinnedTransport as _, ResolvedAddress, ResolvedTarget,
};
use w12_net1::{Kind, listen, text};

struct Made {
    der: CertificateDer<'static>,
    key: Vec<u8>,
    issuer: Issuer<'static, KeyPair>,
}

fn strings(value: Option<&Value>) -> Vec<String> {
    let items = value.and_then(Value::as_array).unwrap_or_default();
    let text = |item: &Value| item.as_str().unwrap().to_string_lossy();
    items.iter().map(text).collect()
}

fn alternative(name: &str) -> SanType {
    let (kind, value) = name.split_once(':').unwrap();
    match kind {
        "DNS" => SanType::DnsName(value.try_into().unwrap()),
        "IP" => SanType::IpAddress(value.parse().unwrap()),
        "URI" => SanType::URI(value.try_into().unwrap()),
        "email" => SanType::Rfc822Name(value.try_into().unwrap()),
        other => panic!("{other}"),
    }
}

/// As `trust.py` makes one.
fn make(want: &Value, made: &HashMap<String, Made>) -> Made {
    let mut params = CertificateParams::default();
    let mut subject = DistinguishedName::new();
    match text(want, "cn").unwrap().as_str() {
        "" => subject.push(DnType::OrganizationName, "invented"),
        cn => subject.push(DnType::CommonName, cn),
    }
    params.distinguished_name = subject;
    params.subject_alt_names = strings(want.get("san"))
        .iter()
        .map(|name| alternative(name))
        .collect();
    if want.get("ca").is_some() {
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    } else {
        params.is_ca = IsCa::ExplicitNoCa;
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    }
    let (from, to) = match text(want, "time").as_deref() {
        None => (-1, 2),
        Some("expired") => (-3, -1),
        Some("future") => (1, 3),
        Some(other) => panic!("{other}"),
    };
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now + from * time::Duration::DAY;
    params.not_after = now + to * time::Duration::DAY;
    let key = match text(want, "key") {
        Some(other) => KeyPair::try_from(made[&other].key.as_slice()).unwrap(),
        None => KeyPair::generate().unwrap(),
    };
    let certificate = match text(want, "issuer") {
        Some(issuer) => params.signed_by(&key, &made[&issuer].issuer),
        None => params.self_signed(&key),
    };
    Made {
        der: certificate.unwrap().der().clone(),
        key: key.serialize_der(),
        issuer: Issuer::new(params, key),
    }
}

fn server(sent: &[&Made]) -> u16 {
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(sent[0].key.clone()));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(sent.iter().map(|c| c.der.clone()).collect(), key)
        .unwrap();
    listen(Kind::Tls(Arc::new(config)))
}

/// `status`, or the code and message of the cause.
async fn fetch(trust: TlsTrust, url: &str) -> String {
    let client = Client::global_with(trust, None);
    match client.fetch(url, RequestInit::default()).await {
        Ok(response) => response.status.to_string(),
        Err(Thrown::Error(failed)) => {
            let cause = failed.cause.unwrap();
            format!("{}: {cause}", cause.code().unwrap_or_default())
        }
        Err(other) => panic!("{other}"),
    }
}

/// The pinned client, which takes the name for this machine.
async fn pinned(trust: TlsTrust, url: &str) -> String {
    let transport = SocketTransport::new(trust);
    let parsed = parse_url(url, None).unwrap();
    let hostname = url.split(['/', ':']).nth(3).unwrap().to_ascii_lowercase();
    let dispatcher = transport.agent(PinnedLookup::new(&ResolvedTarget {
        url: parsed,
        hostname,
        addresses: vec![ResolvedAddress {
            address: "127.0.0.1".to_owned(),
            family: 4,
        }],
    }));
    let request = FetchRequest {
        signal: None,
        method: "GET".to_owned(),
        headers: json::Object::new(),
        body: None,
        redirect: "manual",
        dispatcher,
    };
    match transport.fetch(url, request).await {
        Ok(response) => response.status.to_string(),
        Err(error) => error.message,
    }
}

#[test]
fn names_and_trusted_chains_are_judged_as_node_judges_them() {
    let fixture = json::parse(sb_replay::fixture_str!("sb-net/W12-NET1/trust.json")).unwrap();
    let mut made = HashMap::new();
    let Some(Value::Object(wanted)) = fixture.get("certificates") else {
        panic!("no certificates");
    };
    for (name, want) in wanted.iter() {
        let certificate = make(want, &made);
        made.insert(name.to_string_lossy(), certificate);
    }
    let trusted = strings(fixture.get("trusted"));
    let trust = TlsTrust {
        extra_roots: trusted.iter().map(|name| made[name].der.clone()).collect(),
    };
    let mut wrong = Vec::new();
    let cases = fixture.get("cases").and_then(Value::as_array).unwrap();
    for case in cases {
        let sends = strings(case.get("sends"));
        let host = text(case, "host").unwrap();
        let port = server(&sends.iter().map(|name| &made[name]).collect::<Vec<_>>());
        let url = format!("https://{host}:{port}/");
        let trust = trust.clone();
        let local = host == "localhost" || host == "127.0.0.1";
        let got = run(async move {
            match local {
                true => fetch(trust, &url).await,
                false => pinned(trust, &url).await,
            }
        })
        .unwrap();
        let said = case.get("said").unwrap();
        let want = match (text(said, "code"), text(said, "message")) {
            (Some(code), Some(message)) => format!("{code}: {message}"),
            (None, Some(message)) => message,
            _ => "200".to_owned(),
        };
        if got != want {
            wrong.push(format!("{sends:?} {host}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(cases.len() > 40, "{}", cases.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
