//! W12-APP1, F117.2 and F3.18: the dashboard client of `strada daemon` never sends its tokens
//! through the environment's proxy, whatever host the credential names
//! (`daemon-dashboard-client.test.ts`, "never sends its tokens through the environment's proxy").
#![cfg(unix)]
// A test may unwrap.
#![allow(clippy::unwrap_used)]

mod w10_swt1_world;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use sb_instance::core::operator_credential::operator_credential_path;
use sb_replay::TempDir;
use w10_swt1_world::Install;

/// An address of this machine that the loopback no-proxy list does not name, and the one a
/// listener binds for it: the original's IPv4-mapped one, or where there is no IPv6 another
/// address of the loopback network (which macOS, having IPv6, does not need).
fn unlisted() -> (&'static str, &'static str) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    if TcpStream::connect(format!("[::ffff:127.0.0.1]:{port}")).is_ok() {
        ("::ffff:127.0.0.1", "127.0.0.1")
    } else {
        ("127.0.0.2", "127.0.0.2")
    }
}

/// A listener that keeps the head of each request it answers with `{}`.
fn listener(bind: &str) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind((bind, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut head, mut length) = (String::new(), 0);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(value) = lower.strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                head.push_str(&line);
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            kept.lock().unwrap().push(head);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                  Content-Length: 2\r\nConnection: close\r\n\r\n{}",
            );
        }
    });
    (port, seen)
}

#[test]
fn the_daemon_commands_send_nothing_through_the_environments_proxy() {
    let (host, bind) = unlisted();
    let (dashboard, reached) = listener(bind);
    let (proxy, proxied) = listener("127.0.0.1");
    let install = Install::new();
    let home = TempDir::new().unwrap();
    // As the program sees its own folder: macOS reaches a temporary folder through a link.
    let root = fs::canonicalize(&install.root).unwrap();
    let root = root.to_str().unwrap();
    // `daemon` runs in a prepared checkout, which asks npm for its version first.
    let npm = format!("{}/npm", home.path());
    fs::write(&npm, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&npm, fs::Permissions::from_mode(0o755)).unwrap();
    let credential = operator_credential_path(&home.path(), root);
    let url = if host.contains(':') {
        format!("http://[{host}]:{dashboard}")
    } else {
        format!("http://{host}:{dashboard}")
    };
    fs::create_dir_all(std::path::Path::new(&credential).parent().unwrap()).unwrap();
    fs::write(
        &credential,
        format!(
            "{{\"baseUrl\":\"{url}\",\"pid\":1,\"token\":\"{}\"}}\n",
            "t".repeat(43)
        ),
    )
    .unwrap();
    fs::set_permissions(&credential, fs::Permissions::from_mode(0o600)).unwrap();

    let proxy_url = format!("http://127.0.0.1:{proxy}");
    for args in [&["daemon", "status"][..], &["daemon", "budget", "reset"]] {
        let output = Command::new(format!("{root}/strada-program"))
            .args(args)
            .current_dir(root)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", home.path()))
            .env("HOME", home.path())
            .env("STRADA_HOME", home.path())
            .env("STRADA_ENGINE", "rust")
            .env("STRADA_SOURCE_CHECKOUT", "false")
            // Built from two pieces: it is nobody's.
            .env(
                "ANTHROPIC_API_KEY",
                format!("sk-ant-{}", "invented-key-for-a-test"),
            )
            .env("UNITY_PROJECT_PATH", home.path())
            .env("BIND_HOST", host)
            .env("DASHBOARD_ENABLED", "true")
            .env("DASHBOARD_PORT", dashboard.to_string())
            .env("WEBSOCKET_DASHBOARD_AUTH_TOKEN", "bearer-of-a-test")
            .env("HTTP_PROXY", &proxy_url)
            .env("HTTPS_PROXY", &proxy_url)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        // `{}` is not the shape a status has; what is asked here is where the request went.
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(!said.contains("could not reach"), "{args:?} {said}");
    }

    assert_eq!(*proxied.lock().unwrap(), Vec::<String>::new());
    let reached = reached.lock().unwrap();
    let lines: Vec<&str> = reached
        .iter()
        .filter_map(|head| head.lines().next())
        .collect();
    assert!(lines[0].starts_with("GET /api/"), "{lines:?}");
    assert!(
        lines.contains(&"POST /api/daemon/budget/reset HTTP/1.1"),
        "{lines:?}"
    );
}
