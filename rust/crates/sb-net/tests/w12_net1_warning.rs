//! `NODE_TLS_REJECT_UNAUTHORIZED=0` is told once a process, whichever client connects first: the
//! words of `fixtures/sb-net/W12-NET1/tls.json`. The warning goes to the standard error, so each
//! client is asked in a process of its own, which is this program again.

#![allow(clippy::unwrap_used, clippy::panic)]

mod w12_net1;

use std::process::Command;
use std::sync::Arc;

use rustls::pki_types::ServerName;
use sb_js::json::Value;
use sb_net::common::env_proxy::env_proxy_agent;
use sb_net::net::{Client, Fetch as _, RequestInit, TlsTrust, node_client_config};
use w12_net1::{Certificates, Kind, fixture, listen, server_config};

const CLIENT: &str = "W12_NET1_CLIENT";

async fn connect(client: &str, port: u16) {
    match client {
        "fetch" => {
            let url = format!("https://localhost:{port}/");
            let sent = Client::global_with(TlsTrust::default(), None)
                .fetch(&url, RequestInit::default())
                .await;
            assert!(sent.is_ok());
        }
        "agent" => {
            let agent = env_proxy_agent(&|name| match name {
                "HTTPS_PROXY" => Some("http://127.0.0.1:9".to_owned()),
                "NO_PROXY" => Some("localhost".to_owned()),
                _ => None,
            });
            let host = "localhost".to_owned();
            let trust = TlsTrust::default();
            let socket = agent.unwrap().connect(host, port, None, trust).await;
            assert!(socket.is_ok());
        }
        // As the channels connect.
        "config" => {
            let config = node_client_config(&[]).unwrap();
            let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await;
            tokio_rustls::TlsConnector::from(Arc::new(config))
                .connect(ServerName::try_from("localhost").unwrap(), tcp.unwrap())
                .await
                .unwrap();
        }
        "refused" => {
            // A port nothing listens on: one that was free a moment ago.
            let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("https://127.0.0.1:{}/", free.local_addr().unwrap().port());
            drop(free);
            let sent = Client::global_with(TlsTrust::default(), None)
                .fetch(&url, RequestInit::default())
                .await;
            assert!(sent.is_err());
        }
        "earlier" => sb_net::net::process_warning("an earlier one"),
        other => panic!("{other}"),
    }
}

#[test]
fn the_switch_is_told_once() {
    if let Ok(clients) = std::env::var(CLIENT) {
        let config = server_config(&Certificates::new(), "self-signed", &["http/1.1"], false);
        let port = listen(Kind::Tls(config));
        sb_rt::run(async move {
            for client in clients.split(' ') {
                connect(client, port).await;
            }
        })
        .unwrap();
        return;
    }
    let fixture = fixture();
    let warnings = fixture.get("warnings").and_then(Value::as_array).unwrap();
    let [warning] = warnings else {
        panic!("{warnings:?}");
    };
    let warning = warning.as_str().unwrap().to_string_lossy();
    for clients in ["fetch", "agent", "config", "config agent fetch config"] {
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "the_switch_is_told_once", "--nocapture"])
            .env(CLIENT, clients)
            .env("NODE_TLS_REJECT_UNAUTHORIZED", "0")
            .output()
            .unwrap();
        let said = String::from_utf8(child.stderr).unwrap();
        assert!(child.status.success(), "{clients}: {said}");
        assert_eq!(said.matches(&warning).count(), 1, "{clients}: {said}");
    }

    // `fixtures/sb-net/W12-NET1/warning.ts`: the recorder's last line is its own error's code.
    let recorded = sb_replay::fixture_str!("sb-net/W12-NET1/warning.json");
    let recorded = sb_js::json::parse(recorded).unwrap();
    for (key, clients, silent) in [
        ("refused", "refused", false),
        ("silenced", "refused", true),
        ("second", "earlier refused", false),
    ] {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "the_switch_is_told_once", "--nocapture"])
            .env(CLIENT, clients)
            .env("NODE_TLS_REJECT_UNAUTHORIZED", "0");
        if silent {
            command.env("NODE_NO_WARNINGS", "1");
        }
        let child = command.output().unwrap();
        let said = String::from_utf8(child.stderr).unwrap();
        assert!(child.status.success(), "{key}: {said}");
        let said = said.replace(&format!("(node:{})", child_id(&said)), "(node:<pid>)");
        let expected = recorded.get(key).unwrap().as_str().unwrap();
        let expected = expected.to_string_lossy().replace("ECONNREFUSED\n", "");
        assert_eq!(said, expected, "{key}");
    }
}

/// The process id a warning names, `""` where there is none.
fn child_id(said: &str) -> String {
    let after = said.split_once("(node:").map_or("", |(_, after)| after);
    after.chars().take_while(char::is_ascii_digit).collect()
}
