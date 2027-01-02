//! `scripts/native-binary.mjs` behind a proxy: what it asks over the tunnel, and a redirect of a
//! host that is reached directly to one that is not. Everything is on loopback; the other host's
//! name does not resolve.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use rustls::pki_types::PrivateKeyDer;

type Log = Arc<Mutex<Vec<String>>>;

/// The request line and the `Host` header of the next request.
fn head(reader: &mut impl BufRead) -> (String, String) {
    let (mut first, mut host) = (String::new(), String::new());
    let _ = reader.read_line(&mut first);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim_end().is_empty() {
            return (first.trim_end().to_owned(), host);
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("host")
        {
            value.trim().clone_into(&mut host);
        }
    }
}

/// A proxy that ends each tunnel itself and has nothing, and a host that sends every request on
/// to `https://releases.invalid`.
fn serve(listener: &TcpListener, server: &Arc<rustls::ServerConfig>, log: &Log) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let _ = answer(stream, server, log);
    }
}

fn answer(
    mut stream: TcpStream,
    server: &Arc<rustls::ServerConfig>,
    log: &Log,
) -> std::io::Result<()> {
    let (first, _) = head(&mut BufReader::new(&stream));
    if !first.starts_with("CONNECT ") {
        return stream.write_all(
            b"HTTP/1.1 302 Found\r\nLocation: https://releases.invalid/there\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    }
    log.lock().unwrap().push(first);
    stream.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")?;
    let connection = rustls::ServerConnection::new(server.clone()).unwrap();
    let mut reader = BufReader::new(rustls::StreamOwned::new(connection, stream));
    let (first, host) = head(&mut reader);
    log.lock().unwrap().push(format!("{first} {host}"));
    reader
        .get_mut()
        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
    reader.get_mut().flush()
}

/// What the proxy was asked when the releases are at `base`, `{here}` being a host on loopback.
fn asked(base: &str) -> Vec<String> {
    let dir = sb_replay::TempDir::new().unwrap();
    let made = rcgen::generate_simple_self_signed(["releases.invalid".to_owned()]).unwrap();
    let authority = dir.join("ca.pem");
    std::fs::write(&authority, made.cert.pem()).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let server = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![made.cert.der().clone()],
            PrivateKeyDer::try_from(made.signing_key.serialize_der()).unwrap(),
        )
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let here = format!("http://{}", listener.local_addr().unwrap());
    let log = Log::default();
    let (server, seen) = (Arc::new(server), log.clone());
    std::thread::spawn(move || serve(&listener, &server, &seen));

    let root = PathBuf::from(dir.join("install"));
    std::fs::create_dir_all(root.join("scripts")).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scripts/native-binary.mjs");
    std::fs::copy(script, root.join("scripts/native-binary.mjs")).unwrap();
    std::fs::write(root.join("package.json"), "{\"version\":\"9.8.7\"}").unwrap();
    let module = "const { installNativeBinary } = await import(process.argv[2]);\
        console.log((await installNativeBinary({ baseUrl: process.argv[1], platform: 'linux', \
        arch: 'x64', glibc: '2.39', log() {} })).reason);";
    let mut command = Command::new("node");
    for name in ["HTTP_PROXY", "NO_PROXY", "NODE_USE_ENV_PROXY"] {
        command.env_remove(name).env_remove(name.to_lowercase());
    }
    let ran = command
        .args(["--input-type=module", "-e", module])
        .arg(base.replace("{here}", &here))
        .arg(root.join("scripts/native-binary.mjs"))
        .env("HTTPS_PROXY", &here)
        .env("NODE_EXTRA_CA_CERTS", &authority)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&ran.stdout).into_owned();
    println!("{said}{}", String::from_utf8_lossy(&ran.stderr));
    let asked = log.lock().unwrap().clone();
    asked
}

#[test]
fn the_host_asked_over_the_tunnel_is_named_without_a_port() {
    assert_eq!(
        asked("https://releases.invalid/r"),
        [
            "CONNECT releases.invalid:443 HTTP/1.1",
            "GET /r/strada-9.8.7-SHA256SUMS HTTP/1.1 releases.invalid",
        ]
    );
}

#[test]
fn a_redirect_from_a_direct_host_goes_through_the_proxy() {
    assert_eq!(
        asked("{here}/r"),
        [
            "CONNECT releases.invalid:443 HTTP/1.1",
            "GET /there HTTP/1.1 releases.invalid",
        ]
    );
}
