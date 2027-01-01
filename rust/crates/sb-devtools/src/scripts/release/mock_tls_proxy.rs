//! The smoke's scripted provider for the native program, whose `fetch` no preload can reach.
//!
//! The program is pointed at this loopback proxy with settings it has anyway, `HTTPS_PROXY`
//! and `NODE_EXTRA_CA_CERTS`. A tunnel is ended here, under a certificate of an authority made
//! for the run, and what it carries is answered by [`mock_fetch`], as the preload's requests
//! are. Nothing is passed on to any host.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use rustls::pki_types::PrivateKeyDer;

use crate::scripts::release::mock_kimi_hook::{Answer, FetchCall, mock_fetch};
use crate::scripts::support;

/// How long a silent connection is held.
const PATIENCE: Duration = Duration::from_secs(60);

/// The run's certificate authority. Its key is never written anywhere.
pub struct Authority {
    issuer: Issuer<'static, KeyPair>,
    pem: String,
}

impl Authority {
    pub fn new() -> Result<Authority, String> {
        let key = KeyPair::generate().map_err(text)?;
        let mut params = CertificateParams::new(Vec::<String>::new()).map_err(text)?;
        params
            .distinguished_name
            .push(DnType::CommonName, "strada release smoke");
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let pem = params.self_signed(&key).map_err(text)?.pem();
        Ok(Authority {
            issuer: Issuer::new(params, key),
            pem,
        })
    }

    /// Writes the certificate, for `NODE_EXTRA_CA_CERTS`.
    pub fn write_certificate(&self, path: &str) -> Result<(), String> {
        fs::write(path, &self.pem).map_err(|e| support::fs_error(&e, "open", path))
    }

    fn server_for(&self, host: &str) -> Result<rustls::ServerConfig, String> {
        let key = KeyPair::generate().map_err(text)?;
        let mut params = CertificateParams::new(vec![host.to_owned()]).map_err(text)?;
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let certificate = params.signed_by(&key, &self.issuer).map_err(text)?;
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(text)?
            .with_no_client_auth()
            .with_single_cert(
                vec![certificate.der().clone()],
                PrivateKeyDer::try_from(key.serialize_der()).map_err(text)?,
            )
            .map_err(text)
    }
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// One listener per provider log: a request says nothing of which scenario sent it.
pub struct TlsProxy {
    address: SocketAddr,
}

impl TlsProxy {
    /// Listens on a free loopback port for as long as the tool runs.
    pub fn start(authority: Arc<Authority>, log_path: String) -> io::Result<TlsProxy> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        std::thread::Builder::new()
            .name("smoke-proxy".to_owned())
            .spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { continue };
                    let (authority, log_path) = (Arc::clone(&authority), log_path.clone());
                    // A client that goes away without its answer is its own business.
                    std::thread::spawn(move || {
                        let _ = tunnel(stream, &authority, &log_path);
                    });
                }
            })?;
        Ok(TlsProxy { address })
    }

    /// `http://127.0.0.1:<port>`.
    pub fn origin(&self) -> String {
        format!("http://{}", self.address)
    }
}

/// A request's line and what its headers say of the body.
struct Head {
    method: String,
    target: String,
    length: usize,
}

/// The head of the next request; `None` when the connection ended instead.
fn read_head(reader: &mut impl BufRead) -> io::Result<Option<Head>> {
    let mut first = String::new();
    if reader.read_line(&mut first)? == 0 {
        return Ok(None);
    }
    let mut words = first.split_whitespace();
    let (Some(method), Some(target)) = (words.next(), words.next()) else {
        return Ok(None);
    };
    let mut head = Head {
        method: method.to_owned(),
        target: target.to_owned(),
        length: 0,
    };
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end();
        if line.is_empty() {
            return Ok(Some(head));
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            head.length = value.trim().parse().unwrap_or(0);
        }
    }
}

/// `CONNECT host:port`, then the one request the tunnel carries, over TLS or not.
fn tunnel(stream: TcpStream, authority: &Authority, log_path: &str) -> Result<(), String> {
    stream.set_read_timeout(Some(PATIENCE)).map_err(text)?;
    stream.set_nodelay(true).map_err(text)?;
    let Some(head) = read_head(&mut BufReader::new(&stream)).map_err(text)? else {
        return Ok(());
    };
    if head.method != "CONNECT" {
        return Ok(());
    }
    let (host, port) = head.target.rsplit_once(':').ok_or("no port")?;
    (&stream)
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .map_err(text)?;
    let mut first = [0_u8];
    if stream.peek(&mut first).map_err(text)? == 0 {
        return Ok(());
    }
    // A TLS record of a handshake starts with 22.
    if first[0] != 22 {
        return answer(stream, &origin_of("http", host, port, "80"), log_path);
    }
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let server = authority.server_for(bare)?;
    let connection = rustls::ServerConnection::new(Arc::new(server)).map_err(text)?;
    let secure = rustls::StreamOwned::new(connection, stream);
    answer(secure, &origin_of("https", host, port, "443"), log_path)
}

fn origin_of(scheme: &str, host: &str, port: &str, usual: &str) -> String {
    if port == usual {
        format!("{scheme}://{host}")
    } else {
        format!("{scheme}://{host}:{port}")
    }
}

/// Reads one request and does what the mock says: a response, or the connection dropped,
/// which `fetch` rejects.
fn answer<S: Read + Write>(stream: S, origin: &str, log_path: &str) -> Result<(), String> {
    let mut reader = BufReader::new(stream);
    let Some(head) = read_head(&mut reader).map_err(text)? else {
        return Ok(());
    };
    let mut body = vec![0; head.length];
    reader.read_exact(&mut body).map_err(text)?;
    let url = format!("{origin}{}", head.target);
    let body = (head.length > 0).then(|| String::from_utf8_lossy(&body).into_owned());
    let call = FetchCall {
        url: &url,
        body: body.as_deref(),
    };
    let scripted = mock_fetch(&call, support::date_now(), &mut |line| {
        // Best-effort logging only.
        if let Ok(mut file) = OpenOptions::new().append(true).create(true).open(log_path) {
            let _ = file.write_all(line.as_bytes());
        }
    });
    let Answer::Respond {
        status,
        headers,
        body,
    } = scripted
    else {
        return Ok(());
    };
    let body = body.into_bytes();
    let mut out = format!("HTTP/1.1 {status} Scripted\r\n");
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str(&format!(
        "content-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    ));
    let mut out = out.into_bytes();
    out.extend(body);
    let stream = reader.get_mut();
    stream.write_all(&out).map_err(text)?;
    stream.flush().map_err(text)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::io::{BufReader, Read, Write};
    use std::net::TcpStream;
    use std::sync::Arc;

    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, ServerName};

    use super::{Authority, TlsProxy, read_head};
    use sb_log::runtime_paths::Env;

    use crate::scripts::support;

    /// What one request through the proxy is answered with, `""` when the connection drops.
    fn ask(authority: &Authority, proxy: &TlsProxy, path: &str) -> String {
        let mut stream = TcpStream::connect(proxy.origin().trim_start_matches("http://")).unwrap();
        stream
            .write_all(b"CONNECT api.kimi.com:443 HTTP/1.1\r\n\r\n")
            .unwrap();
        let mut reply = BufReader::new(&stream);
        assert!(read_head(&mut reply).unwrap().is_some());
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_slice(authority.pem.as_bytes()).unwrap())
            .unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = ServerName::try_from("api.kimi.com").unwrap();
        let connection = rustls::ClientConnection::new(Arc::new(config), name).unwrap();
        let mut secure = rustls::StreamOwned::new(connection, stream);
        write!(secure, "GET {path} HTTP/1.1\r\nhost: api.kimi.com\r\n\r\n").unwrap();
        let mut answer = Vec::new();
        // A dropped connection ends without TLS's goodbye, which reads as an error.
        let _ = secure.read_to_end(&mut answer);
        String::from_utf8(answer).unwrap()
    }

    #[test]
    fn a_tunnel_is_answered_by_the_mock_under_the_run_s_authority() {
        let root = support::make_temp(&Env::default(), "strada-proxy-").unwrap();
        let log = format!("{root}/mock-provider.log");
        let authority = Arc::new(Authority::new().unwrap());
        let proxy = TlsProxy::start(Arc::clone(&authority), log.clone()).unwrap();
        let models = ask(&authority, &proxy, "/coding/v1/models");
        let nowhere = ask(&authority, &proxy, "/elsewhere");
        let logged = std::fs::read_to_string(&log).unwrap();
        support::remove_all(&root);
        assert!(models.starts_with("HTTP/1.1 200 "), "{models}");
        assert!(models.contains("kimi-for-coding"), "{models}");
        assert_eq!(nowhere, "");
        assert!(logged.contains("https://api.kimi.com/coding/v1/models"));
        assert!(logged.contains("\"blocked\""), "{logged}");
    }
}
