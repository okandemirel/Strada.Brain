//! TLS as Node does it: the roots a certificate is checked against, what OpenSSL would say of one
//! that is refused or of a handshake that fails, and `NODE_TLS_REJECT_UNAUTHORIZED`.

use std::cell::RefCell;
use std::io;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, Once};
use std::task::{Context, Poll};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{WebPkiServerVerifier, verify_server_name};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::{AlertDescription, CertificateError, DigitallySignedStruct, SignatureScheme};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use x509_parser::prelude::{FromDer, X509Certificate};

use crate::net::connect::IoStream;
use crate::net::thrown::{ErrorInfo, Thrown};

// ── NODE_TLS_REJECT_UNAUTHORIZED ───────────────────────────────────────────

/// `getAllowUnauthorized`, which Node asks whenever it connects: exactly `"0"` turns the check
/// off, and the first time it says so.
fn unchecked() -> bool {
    sb_log::runtime_paths::env_var("NODE_TLS_REJECT_UNAUTHORIZED").as_deref() == Some("0")
}

pub(crate) fn warn_if_unchecked() {
    static SAID: Once = Once::new();
    if unchecked() {
        SAID.call_once(|| {
            eprintln!(
                "(node:{}) Warning: Setting the NODE_TLS_REJECT_UNAUTHORIZED environment variable \
                 to '0' makes TLS connections and HTTPS requests insecure by disabling \
                 certificate verification.\n(Use `node --trace-warnings ...` to show where the \
                 warning was created)",
                std::process::id()
            );
        });
    }
}

// ── The roots ──────────────────────────────────────────────────────────────

/// The roots a server's certificate is checked against.
#[derive(Clone, Default)]
pub struct TlsTrust {
    /// Trusted besides Mozilla's roots and `NODE_EXTRA_CA_CERTS`.
    pub extra_roots: Vec<CertificateDer<'static>>,
}

impl TlsTrust {
    pub(crate) fn config(&self) -> Result<Arc<rustls::ClientConfig>, Thrown> {
        let mut config = node_client_config(&self.extra_roots).map_err(Thrown::error)?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::new(config))
    }
}

/// The TLS of Node's connections: Mozilla's roots, `NODE_EXTRA_CA_CERTS` and `extra`, checked and
/// worded as OpenSSL does. No protocol is offered.
pub fn node_client_config(extra: &[CertificateDer<'_>]) -> Result<rustls::ClientConfig, String> {
    let from_environment = sb_log::runtime_paths::startup_env_var_os("NODE_EXTRA_CA_CERTS")
        .filter(|path| !path.is_empty())
        .and_then(|path| CertificateDer::pem_file_iter(path).ok())
        .into_iter()
        .flatten()
        .flatten();
    let trusted = from_environment
        .chain(extra.iter().map(|c| c.clone().into_owned()))
        .collect::<Vec<_>>();
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    config_of(roots, trusted)
}

/// `new Agent({ connect: { ca } })`: `ca` is all that is trusted.
pub(crate) fn own_roots_config(
    ca: &[CertificateDer<'static>],
) -> Result<Arc<rustls::ClientConfig>, Thrown> {
    let mut config =
        config_of(rustls::RootCertStore::empty(), ca.to_vec()).map_err(Thrown::error)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

fn config_of(
    mut roots: rustls::RootCertStore,
    trusted: Vec<CertificateDer<'static>>,
) -> Result<rustls::ClientConfig, String> {
    // One that cannot be a root is passed over.
    roots.add_parsable_certificates(trusted.iter().cloned());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let chain = if roots.is_empty() {
        None
    } else {
        Some(
            WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
                .build()
                .map_err(|e| e.to_string())?,
        )
    };
    Ok(
        rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NodeVerifier {
                chain,
                trusted,
                provider,
            }))
            .with_no_client_auth(),
    )
}

/// The certificates of a PEM text; what is not one is passed over.
pub(crate) fn pem_certificates(pem: &[u8]) -> Vec<CertificateDer<'static>> {
    CertificateDer::pem_slice_iter(pem).flatten().collect()
}

// ── The check ──────────────────────────────────────────────────────────────

/// webpki's check, with what OpenSSL does otherwise: it takes a server whose own certificate is
/// trusted, even one marked as an authority, and it names a refusal by the chain it could build.
#[derive(Debug)]
struct NodeVerifier {
    chain: Option<Arc<WebPkiServerVerifier>>,
    /// The certificates trusted besides Mozilla's roots.
    trusted: Vec<CertificateDer<'static>>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for NodeVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if unchecked() {
            warn_if_unchecked();
            return Ok(ServerCertVerified::assertion());
        }
        let outcome = match &self.chain {
            Some(chain) => {
                chain.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
            }
            None => Err(CertificateError::UnknownIssuer.into()),
        };
        match outcome {
            // webpki looks at the validity period before it objects to the authority mark.
            Err(rustls::Error::InvalidCertificate(CertificateError::Other(_)))
                if self.trusted.iter().any(|c| c == end_entity) =>
            {
                let parsed = ParsedCertificate::try_from(end_entity)?;
                verify_server_name(&parsed, server_name)?;
                Ok(ServerCertVerified::assertion())
            }
            Err(rustls::Error::InvalidCertificate(error)) => {
                Err(rustls::Error::InvalidCertificate(self.as_openssl(
                    error,
                    end_entity,
                    intermediates,
                    now,
                )))
            }
            other => other,
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        if unchecked() {
            // webpki cannot read every certificate OpenSSL can.
            return verify_tls12_signature(message, cert, dss, algorithms)
                .or_else(|_| Ok(HandshakeSignatureValid::assertion()));
        }
        verify_tls12_signature(message, cert, dss, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        if unchecked() {
            return verify_tls13_signature(message, cert, dss, algorithms)
                .or_else(|_| Ok(HandshakeSignatureValid::assertion()));
        }
        verify_tls13_signature(message, cert, dss, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn self_issued(certificate: &X509Certificate<'_>) -> bool {
    certificate.subject().as_raw() == certificate.issuer().as_raw()
}

/// A refusal in Node's words, carried through rustls.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
struct Refusal {
    message: &'static str,
    code: &'static str,
}

const HINT: &str =
    "; if the root CA is installed locally, try running Node.js with --use-system-ca";

impl NodeVerifier {
    /// OpenSSL reports the last fault it finds: the validity periods after the chain, the
    /// server's own last of all.
    fn as_openssl(
        &self,
        error: CertificateError,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        now: UnixTime,
    ) -> CertificateError {
        use CertificateError as Cert;
        if matches!(
            error,
            Cert::NotValidForName | Cert::NotValidForNameContext { .. }
        ) {
            return error;
        }
        let Ok((_, leaf)) = X509Certificate::from_der(end_entity) else {
            return error;
        };
        let issuers = |wanted: &X509Certificate<'_>| {
            self.trusted
                .iter()
                .map(|c| &c[..])
                .chain(intermediates.iter().map(|c| &c[..]))
                .filter_map(|der| X509Certificate::from_der(der).ok())
                .map(|(_, certificate)| certificate)
                .find(|c| c.subject().as_raw() == wanted.issuer().as_raw())
        };
        let mut chain = vec![leaf];
        while chain.len() < 16 {
            let Some(top) = chain.last() else { break };
            if self_issued(top) {
                break;
            }
            let Some(next) = issuers(top) else { break };
            chain.push(next);
        }
        let at = i64::try_from(now.as_secs()).unwrap_or(i64::MAX);
        let refused =
            |message, code| Cert::Other(rustls::OtherError(Arc::new(Refusal { message, code })));
        for certificate in &chain {
            let validity = certificate.validity();
            if at < validity.not_before.timestamp() {
                return refused("certificate is not yet valid", "CERT_NOT_YET_VALID");
            }
            if at > validity.not_after.timestamp() {
                return refused("certificate has expired", "CERT_HAS_EXPIRED");
            }
        }
        match error {
            // A certificate that issued itself is its own end, whoever else has its name.
            Cert::BadSignature if !(chain.len() == 1 && self_issued(&chain[0])) => {
                refused("certificate signature failure", "CERT_SIGNATURE_FAILURE")
            }
            Cert::InvalidPurpose | Cert::InvalidPurposeContext { .. } => {
                refused("unsuitable certificate purpose", "INVALID_PURPOSE")
            }
            Cert::UnknownIssuer | Cert::Other(_) | Cert::BadSignature => {
                let alone = chain.len() == 1;
                let own = chain.last().is_some_and(self_issued);
                match (own, alone) {
                    (true, true) => {
                        refused("self-signed certificate", "DEPTH_ZERO_SELF_SIGNED_CERT")
                    }
                    (true, false) => refused(
                        "self-signed certificate in certificate chain",
                        "SELF_SIGNED_CERT_IN_CHAIN",
                    ),
                    (false, true) => refused(
                        "unable to verify the first certificate",
                        "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
                    ),
                    (false, false) => refused(
                        "unable to get local issuer certificate",
                        "UNABLE_TO_GET_ISSUER_CERT_LOCALLY",
                    ),
                }
            }
            other => other,
        }
    }
}

// ── What a failed connection is called ─────────────────────────────────────

/// The first bytes a server sent: OpenSSL tells by them what is wrong with an answer.
#[derive(Clone, Default)]
pub(crate) struct Head(Rc<RefCell<Vec<u8>>>);

/// A stream that keeps the first five bytes read of it.
pub(crate) struct Sniffed {
    io: Box<dyn IoStream>,
    head: Head,
}

impl Sniffed {
    pub(crate) fn new(io: Box<dyn IoStream>, head: Head) -> Self {
        Self { io, head }
    }
}

impl AsyncRead for Sniffed {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let read = Pin::new(&mut self.io).poll_read(cx, buf);
        let mut head = self.head.0.borrow_mut();
        let wanted = 5usize.saturating_sub(head.len());
        head.extend(buf.filled().iter().skip(before).take(wanted));
        read
    }
}

impl AsyncWrite for Sniffed {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

/// An error of OpenSSL: its reason number, where it came from and its words.
#[derive(Clone, Copy)]
struct OpenSsl<'a> {
    number: u32,
    function: &'a str,
    reason: &'a str,
    source: &'a str,
}

const fn openssl(
    number: u32,
    function: &'static str,
    reason: &'static str,
    source: &'static str,
) -> OpenSsl<'static> {
    OpenSsl {
        number,
        function,
        reason,
        source,
    }
}

const WRONG_VERSION: OpenSsl = openssl(
    0x10B,
    "tls_validate_record_header",
    "wrong version number",
    "record/methods/tlsany_meth.c:78",
);
const TOO_LONG: OpenSsl = openssl(
    0x092,
    "tls_validate_record_header",
    "data length too long",
    "record/methods/tlsany_meth.c:121",
);
const UNKNOWN_RECORD: OpenSsl = openssl(
    0x0F4,
    "ssl3_read_bytes",
    "unexpected message",
    "record/rec_layer_s3.c:855",
);
const OUT_OF_TURN: OpenSsl = openssl(
    0x0F4,
    "ossl_statem_client_read_transition",
    "unexpected message",
    "statem/statem_clnt.c:423",
);
const UNSUPPORTED: OpenSsl = openssl(
    0x102,
    "ssl_choose_client_version",
    "unsupported protocol",
    "statem/statem_lib.c:2407",
);
const UNKNOWN_CIPHER: OpenSsl = openssl(
    0x0F8,
    "set_client_ciphersuite",
    "unknown cipher returned",
    "statem/statem_clnt.c:1399",
);
const BAD_MAC: OpenSsl = openssl(
    0x119,
    "tls_get_more_records",
    "decryption failed or bad record mac",
    "record/methods/tls_common.c:874",
);

/// The alerts OpenSSL names.
const ALERTS: [(u8, &str); 33] = [
    (10, "ssl/tls alert unexpected message"),
    (20, "ssl/tls alert bad record mac"),
    (21, "tlsv1 alert decryption failed"),
    (22, "tlsv1 alert record overflow"),
    (30, "ssl/tls alert decompression failure"),
    (40, "ssl/tls alert handshake failure"),
    (41, "ssl/tls alert no certificate"),
    (42, "ssl/tls alert bad certificate"),
    (43, "ssl/tls alert unsupported certificate"),
    (44, "ssl/tls alert certificate revoked"),
    (45, "ssl/tls alert certificate expired"),
    (46, "ssl/tls alert certificate unknown"),
    (47, "ssl/tls alert illegal parameter"),
    (48, "tlsv1 alert unknown ca"),
    (49, "tlsv1 alert access denied"),
    (50, "tlsv1 alert decode error"),
    (51, "tlsv1 alert decrypt error"),
    (60, "tlsv1 alert export restriction"),
    (70, "tlsv1 alert protocol version"),
    (71, "tlsv1 alert insufficient security"),
    (80, "tlsv1 alert internal error"),
    (86, "tlsv1 alert inappropriate fallback"),
    (90, "tlsv1 alert user cancelled"),
    (100, "tlsv1 alert no renegotiation"),
    (109, "tlsv13 alert missing extension"),
    (110, "tlsv1 unsupported extension"),
    (111, "tlsv1 certificate unobtainable"),
    (112, "tlsv1 unrecognized name"),
    (113, "tlsv1 bad certificate status response"),
    (114, "tlsv1 bad certificate hash value"),
    (115, "tlsv1 alert unknown psk identity"),
    (116, "tlsv13 alert certificate required"),
    (120, "tlsv1 alert no application protocol"),
];

/// OpenSSL's message, which begins with the address of the thread it was made on.
fn words(error: OpenSsl<'_>, after: &str) -> String {
    let OpenSsl {
        number,
        function,
        reason,
        source,
    } = error;
    format!(
        "0000000000000000:error:{:08X}:SSL routines:{function}:{reason}:\
         ../deps/openssl/openssl/ssl/{source}:{after}\n",
        0x0A00_0000 + number
    )
}

impl OpenSsl<'_> {
    fn fault(self) -> Fault {
        self.fault_after("")
    }

    fn fault_after(self, after: &str) -> Fault {
        let message = words(self, after);
        let name = self.reason.to_ascii_uppercase().replace(' ', "_");
        // A damaged record is met by the read of an answer.
        let request = (self.number != BAD_MAC.number)
            .then(|| (format!("write EPROTO {message}"), "EPROTO".to_owned()));
        Fault {
            message,
            code: format!("ERR_SSL_{name}"),
            request,
        }
    }
}

/// What `fetch` says of a failed TLS connection, and an `https.request` whose handshake failed
/// where that is something else.
struct Fault {
    message: String,
    code: String,
    request: Option<(String, String)>,
}

impl Fault {
    fn plain(message: impl Into<String>, code: &str) -> Self {
        Self {
            message: message.into(),
            code: code.to_owned(),
            request: None,
        }
    }
}

const DISCONNECTED: &str =
    "Client network socket disconnected before secure TLS connection was established";

fn disconnected() -> Fault {
    Fault::plain(DISCONNECTED, "ECONNRESET")
}

pub(crate) fn disconnected_before_tls() -> Thrown {
    Thrown::coded("Error", DISCONNECTED, "ECONNRESET")
}

fn alert(description: AlertDescription) -> Fault {
    let number = u8::from(description);
    let known = ALERTS.iter().find(|(n, _)| *n == number);
    let unnamed = format!("reason({})", 1000 + u32::from(number));
    let reason = known.map_or(unnamed.as_str(), |(_, reason)| reason);
    let after = format!("SSL alert number {number}");
    let named = OpenSsl {
        number: 1000 + u32::from(number),
        function: "ssl3_read_bytes",
        reason,
        source: "record/rec_layer_s3.c:918",
    };
    let fault = named.fault_after(&after);
    match known {
        Some(_) => fault,
        // `fetch` only sees the connection end.
        None => Fault {
            request: fault.request,
            ..disconnected()
        },
    }
}

/// An answer that is not TLS, or is broken TLS.
fn unreadable(head: &Head) -> Fault {
    let head = head.0.borrow();
    let kind = match *head.as_slice() {
        // OpenSSL waits for a record's header; one that never comes whole is a hang-up.
        [_] | [_, _] | [_, _, _] | [_, _, _, _] => return disconnected(),
        [_, major, ..] if major != 3 => WRONG_VERSION,
        [_, _, _, high, low] if u16::from_be_bytes([high, low]) > 16_640 => TOO_LONG,
        [content, ..] if !(20..=23).contains(&content) => UNKNOWN_RECORD,
        // Of a connection whose bytes were not watched: an answer that is not TLS.
        [] => WRONG_VERSION,
        _ => OUT_OF_TURN,
    };
    kind.fault()
}

fn fault(error: &rustls::Error, host: &str, head: &Head) -> Fault {
    use CertificateError as Cert;
    let certificate = |message: String, code: &str| Fault::plain(message, code);
    match error {
        rustls::Error::InvalidCertificate(refused) => match refused {
            Cert::Expired | Cert::ExpiredContext { .. } => {
                certificate("certificate has expired".into(), "CERT_HAS_EXPIRED")
            }
            Cert::NotValidYet | Cert::NotValidYetContext { .. } => {
                certificate("certificate is not yet valid".into(), "CERT_NOT_YET_VALID")
            }
            Cert::NotValidForName => altname(host, &[]),
            Cert::NotValidForNameContext { presented, .. } => altname(host, presented),
            other => {
                let known = match other {
                    Cert::Other(other) => other.0.downcast_ref::<Refusal>(),
                    _ => None,
                };
                let (message, code) = known.map_or(
                    (
                        "unable to verify the first certificate",
                        "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
                    ),
                    |r| (r.message, r.code),
                );
                let hint = matches!(
                    code,
                    "DEPTH_ZERO_SELF_SIGNED_CERT" | "UNABLE_TO_VERIFY_LEAF_SIGNATURE"
                );
                certificate(format!("{message}{}", if hint { HINT } else { "" }), code)
            }
        },
        rustls::Error::AlertReceived(description) => alert(*description),
        rustls::Error::InvalidMessage(_) => unreadable(head),
        rustls::Error::InappropriateMessage { .. }
        | rustls::Error::InappropriateHandshakeMessage { .. } => OUT_OF_TURN.fault(),
        rustls::Error::PeerIncompatible(_) => UNSUPPORTED.fault(),
        rustls::Error::PeerMisbehaved(rustls::PeerMisbehaved::SelectedUnofferedCipherSuite) => {
            UNKNOWN_CIPHER.fault()
        }
        rustls::Error::DecryptError => BAD_MAC.fault(),
        // Not seen of Node: rustls's words.
        other => certificate(other.to_string(), "ERR_SSL_PROTOCOL_ERROR"),
    }
}

/// Node's error of `fetch` for a failed TLS connection.
pub(crate) fn tls_error(error: &rustls::Error, host: &str, head: &Head) -> Thrown {
    let fault = fault(error, host, head);
    Thrown::coded("Error", fault.message, &fault.code)
}

/// Node's error of an `https.request` whose handshake failed.
pub(crate) fn request_error(error: &rustls::Error, host: &str, head: &Head) -> Thrown {
    let fault = fault(error, host, head);
    let Some((message, code)) = fault.request else {
        return Thrown::coded("Error", fault.message, &fault.code);
    };
    Thrown::from(ErrorInfo {
        name: "Error".to_owned(),
        message: message.into(),
        code: Some(code.into()),
        errno: Some(-71.0),
        syscall: Some("write".into()),
        ..ErrorInfo::default()
    })
}

/// The message and code of an `https.request` that failed with the TLS fault inside `error`, in
/// its `handshake` or later.
pub fn request_fault(error: &io::Error, host: &str, handshake: bool) -> Option<(String, String)> {
    let error = error.get_ref()?.downcast_ref::<rustls::Error>()?;
    let fault = fault(error, host, &Head::default());
    Some(match fault.request {
        Some(written) if handshake => written,
        _ => (fault.message, fault.code),
    })
}

fn altname(host: &str, presented: &[String]) -> Fault {
    // rustls names them `DnsName("x")` and `IpAddress(y)`.
    let node = |name: &String| {
        let dns = name
            .strip_prefix("DnsName(\"")
            .and_then(|n| n.strip_suffix("\")"));
        let ip = name
            .strip_prefix("IpAddress(")
            .and_then(|n| n.strip_suffix(')'));
        match (dns, ip) {
            (Some(dns), _) => format!("DNS:{dns}"),
            (_, Some(ip)) => format!("IP Address:{ip}"),
            _ => name.clone(),
        }
    };
    let names = presented.iter().map(node).collect::<Vec<_>>().join(", ");
    Fault::plain(
        format!(
            "Hostname/IP does not match certificate's altnames: Host: {host}. is not in the \
             cert's altnames: {names}"
        ),
        "ERR_TLS_CERT_ALTNAME_INVALID",
    )
}
