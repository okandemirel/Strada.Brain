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
}
