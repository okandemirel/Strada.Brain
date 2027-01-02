//! The certificates and servers of `fixtures/sb-net/W12-NET1/record-tls.ts`, made with rcgen and
//! rustls. Each server answers one connection after another on 127.0.0.1.

#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sb_js::json::{self, Value};

pub fn fixture() -> Value {
    json::parse(sb_replay::fixture_str!("sb-net/W12-NET1/tls.json")).unwrap()
}

pub fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|t| t.to_string_lossy())
}

#[derive(Clone, Copy, PartialEq)]
enum Time {
    Valid,
    Expired,
    Future,
}

struct Made {
    der: CertificateDer<'static>,
    key: Vec<u8>,
    issuer: Issuer<'static, KeyPair>,
}

struct Want<'a> {
    text: &'a str,
    ca: bool,
    time: Time,
    san: &'a str,
    purpose: ExtendedKeyUsagePurpose,
}

const LEAF: Want<'static> = Want {
    text: "leaf",
    ca: false,
    time: Time::Valid,
    san: "localhost",
    purpose: ExtendedKeyUsagePurpose::ServerAuth,
};

fn authority(text: &str) -> Want<'_> {
    Want {
        text,
        ca: true,
        ..LEAF
    }
}

fn make(want: Want<'_>, issuer: Option<&Made>) -> Made {
    let leaf = !want.ca || want.text.starts_with("leaf");
    let names = if leaf {
        vec![want.san.to_owned()]
    } else {
        Vec::new()
    };
    let mut params = CertificateParams::new(names).unwrap();
    params.distinguished_name = rcgen::DistinguishedName::new();
    params
        .distinguished_name
        .push(DnType::CommonName, want.text);
    params.is_ca = if want.ca {
        IsCa::Ca(BasicConstraints::Unconstrained)
    } else {
        IsCa::ExplicitNoCa
    };
    if leaf {
        params.extended_key_usages = vec![want.purpose];
    }
    let now = time::OffsetDateTime::now_utc();
    let day = time::Duration::DAY;
    let (from, to) = match want.time {
        Time::Valid => (now - day, now + 2 * day),
        Time::Expired => (now - 3 * day, now - day),
        Time::Future => (now + day, now + 3 * day),
    };
    params.not_before = from;
    params.not_after = to;
    let key = KeyPair::generate().unwrap();
    let der = match issuer {
        Some(issuer) => params.signed_by(&key, &issuer.issuer),
        None => params.self_signed(&key),
    };
    let der = der.unwrap().der().clone();
    Made {
        der,
        key: key.serialize_der(),
        issuer: Issuer::new(params, key),
    }
}

/// What a server sends, the key of its first certificate, and what the client trusts.
pub struct Certificates {
    pub chains: Vec<(&'static str, Vec<CertificateDer<'static>>, Vec<u8>)>,
    pub trusted: Vec<CertificateDer<'static>>,
}

impl Certificates {
    pub fn new() -> Self {
        let trusted = make(authority("trusted root"), None);
        let trusted_inter = make(authority("trusted intermediate"), Some(&trusted));
        let unknown = make(authority("unknown root"), None);
        let unknown_inter = make(authority("unknown intermediate"), Some(&unknown));
        let old = |text| Want {
            time: Time::Expired,
            ..authority(text)
        };
        let old_inter = make(old("old intermediate"), Some(&trusted));
        let old_root = make(old("old root"), None);
        let impostor = make(authority("trusted root"), None);
        let expired = || Want {
            time: Time::Expired,
            ..LEAF
        };
        let future = || Want {
            time: Time::Future,
            ..LEAF
        };
        let wrong = || Want {
            san: "wrong.test",
            ..LEAF
        };
        let client = Want {
            purpose: ExtendedKeyUsagePurpose::ClientAuth,
            ..LEAF
        };
        let own = make(LEAF, None);
        let own_ca = make(authority("leaf own authority"), None);
        let mut chains = Vec::new();
        let mut server = |name, leaf: &Made, sent: &[&Made]| {
            let mut chain = vec![leaf.der.clone()];
            chain.extend(sent.iter().map(|c| c.der.clone()));
            chains.push((name, chain, leaf.key.clone()));
        };
        let of = |want, issuer| make(want, issuer);
        server("good", &of(LEAF, Some(&trusted)), &[]);
        server(
            "good-intermediate",
            &of(LEAF, Some(&trusted_inter)),
            &[&trusted_inter],
        );
        server("self-signed", &of(LEAF, None), &[]);
        server("self-signed-ca", &of(Want { ca: true, ..LEAF }, None), &[]);
        server("root-in-chain", &of(LEAF, Some(&unknown)), &[&unknown]);
        server(
            "root-and-intermediate",
            &of(LEAF, Some(&unknown_inter)),
            &[&unknown_inter, &unknown],
        );
        server(
            "no-root",
            &of(LEAF, Some(&unknown_inter)),
            &[&unknown_inter],
        );
        server("leaf-only", &of(LEAF, Some(&unknown)), &[]);
        server("intermediate-missing", &of(LEAF, Some(&trusted_inter)), &[]);
        server("expired", &of(expired(), Some(&trusted)), &[]);
        server("expired-self-signed", &of(expired(), None), &[]);
        server("expired-unknown", &of(expired(), Some(&unknown)), &[]);
        server(
            "expired-intermediate",
            &of(LEAF, Some(&old_inter)),
            &[&old_inter],
        );
        server(
            "expired-root-sent",
            &of(LEAF, Some(&old_root)),
            &[&old_root],
        );
        server("not-yet-valid", &of(future(), Some(&trusted)), &[]);
        server("not-yet-valid-self-signed", &of(future(), None), &[]);
        server("wrong-name", &of(wrong(), Some(&trusted)), &[]);
        server("wrong-name-self-signed", &of(wrong(), None), &[]);
        server("wrong-name-unknown", &of(wrong(), Some(&unknown)), &[]);
        server("impostor", &of(LEAF, Some(&impostor)), &[]);
        server("impostor-sent", &of(LEAF, Some(&impostor)), &[&impostor]);
        server("client-purpose", &of(client, Some(&trusted)), &[]);
        server("trusted-self-signed", &own, &[]);
        server("trusted-self-signed-ca", &own_ca, &[]);
        server("revoked", &of(LEAF, Some(&trusted)), &[]);
        Self {
            chains,
            trusted: vec![trusted.der.clone(), own.der.clone(), own_ca.der.clone()],
        }
    }
}

const OK: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok";

#[derive(Clone)]
pub enum Kind {
    /// A certificate of [`Certificates`] by name.
    Tls(Arc<rustls::ServerConfig>),
    /// As `Tls`, but the answer arrives damaged.
    Damaged(Arc<rustls::ServerConfig>),
    /// These bytes in answer to the hello.
    Raw(Vec<u8>),
}

pub fn server_config(
    certificates: &Certificates,
    name: &str,
    alpn: &[&str],
    asks_for_a_certificate: bool,
) -> Arc<rustls::ServerConfig> {
    let (_, chain, key) = certificates
        .chains
        .iter()
        .find(|(n, _, _)| *n == name)
        .unwrap_or_else(|| panic!("no certificate {name}"));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap();
    let builder = if asks_for_a_certificate {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(certificates.trusted[0].clone()).unwrap();
        let verifier =
            rustls::server::WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider)
                .build()
                .unwrap();
        builder.with_client_cert_verifier(verifier)
    } else {
        builder.with_no_client_auth()
    };
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.clone()));
    let mut config = builder.with_single_cert(chain.clone(), key).unwrap();
    config.alpn_protocols = alpn.iter().map(|p| p.as_bytes().to_vec()).collect();
    Arc::new(config)
}

fn serve(mut socket: TcpStream, kind: Kind) {
    let mut hello = [0_u8; 4096];
    let (config, damaged) = match kind {
        Kind::Raw(bytes) => {
            let _ = socket.read(&mut hello);
            let _ = socket.write_all(&bytes);
            let _ = socket.shutdown(std::net::Shutdown::Write);
            while matches!(socket.read(&mut hello), Ok(1..)) {}
            return;
        }
        Kind::Tls(config) => (config, false),
        Kind::Damaged(config) => (config, true),
    };
    let mut tls = rustls::ServerConnection::new(config).unwrap();
    let mut request = Vec::new();
    loop {
        while tls.wants_write() {
            if tls.write_tls(&mut socket).is_err() {
                return;
            }
        }
        if !matches!(tls.read_tls(&mut socket), Ok(1..)) {
            return;
        }
        let processed = tls.process_new_packets();
        while tls.wants_write() {
            if tls.write_tls(&mut socket).is_err() {
                return;
            }
        }
        if processed.is_err() {
            break;
        }
        let mut part = [0_u8; 4096];
        if let Ok(read) = tls.reader().read(&mut part) {
            request.extend_from_slice(&part[..read]);
        }
        if request.windows(4).any(|w| w == b"\r\n\r\n") {
            tls.writer().write_all(OK).unwrap();
            let mut answer = Vec::new();
            while tls.wants_write() {
                tls.write_tls(&mut answer).unwrap();
            }
            if damaged && let Some(last) = answer.last_mut() {
                *last ^= 1;
            }
            let _ = socket.write_all(&answer);
            break;
        }
    }
    let _ = socket.shutdown(std::net::Shutdown::Write);
    while matches!(socket.read(&mut hello), Ok(1..)) {}
}

/// The port of a server of `kind`, which lives as long as the process.
pub fn listen(kind: Kind) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let kind = kind.clone();
            std::thread::spawn(move || serve(socket.unwrap(), kind));
        }
    });
    port
}

pub fn hex(text: &str) -> Vec<u8> {
    let digit = |c: u8| (c as char).to_digit(16).unwrap() as u8;
    text.as_bytes()
        .chunks(2)
        .map(|pair| digit(pair[0]) * 16 + digit(pair[1]))
        .collect()
}

/// The server of one case of the fixture.
pub fn server_of(case: &Value, fixture: &Value, certificates: &Certificates) -> (String, u16) {
    let tls = |name: &str| Kind::Tls(server_config(certificates, name, &["http/1.1"], false));
    if let Some(name) = text(case, "certificate") {
        return (name.clone(), listen(tls(&name)));
    }
    if let Some(name) = text(case, "raw") {
        let bytes = text(fixture.get("raw").unwrap(), &name).unwrap();
        return (name, listen(Kind::Raw(hex(&bytes))));
    }
    if case.get("damaged").is_some() {
        let config = server_config(certificates, "good", &["http/1.1"], false);
        return ("damaged".to_owned(), listen(Kind::Damaged(config)));
    }
    let name = text(case, "server").unwrap();
    let good = |alpn: &[&str], asks| Kind::Tls(server_config(certificates, "good", alpn, asks));
    let kind = match name.as_str() {
        // rustls cannot speak TLS 1.1: the alert such a server answers with.
        "tls 1.1 only" => Kind::Raw(hex("15030100020246")),
        "h2 only" => good(&["h2"], false),
        "h2 or http/1.1" => good(&["h2", "http/1.1"], false),
        "asks for a certificate" => good(&["http/1.1"], true),
        other => panic!("{other}"),
    };
    (name, listen(kind))
}
