//! A proxy that hangs up right after its 200: which of its two texts the agent's request fails
//! with, by when the end comes. `fixtures/sb-net/F1-DIFF/record-hang-up.ts` recorded them from the
//! original, forty times each with the same answer, and with them what a connection that is reset
//! during the handshake gives the agent and `fetch`.

#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener};
use std::time::Duration;

use sb_js::json::{self, Value};
use sb_net::common::env_proxy::env_proxy_agent;
use sb_net::net::{Client, Fetch as _, RequestInit, Thrown, TlsTrust};

fn proxy(mode: String) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let mut socket = socket.unwrap();
            let mut data = [0_u8; 4096];
            if !mode.starts_with("fetch") {
                let _ = socket.read(&mut data);
                let _ = socket.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n");
            }
            if mode.contains("reset") {
                // Closed with the rest of the hello unread, which sends a reset.
                let _ = socket.read(&mut [0; 16]);
                continue;
            }
            match mode.as_str() {
                "10ms later" => std::thread::sleep(Duration::from_millis(10)),
                "after the hello" | "fetch, end after the hello" => {
                    let _ = socket.read(&mut data);
                }
                _ => {}
            }
            let _ = socket.shutdown(Shutdown::Write);
            // Held open so that what the client still sends is not answered with a reset.
            std::thread::spawn(move || while matches!(socket.read(&mut data), Ok(1..)) {});
        }
    });
    port
}

#[test]
fn a_hang_up_is_worded_by_when_it_is_seen() {
    let cases = json::parse(include_str!(
        "../../../fixtures/sb-net/F1-DIFF/hang-up.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let text = |key| {
            case.get(key)
                .and_then(Value::as_str)
                .unwrap()
                .to_string_lossy()
        };
        let (mode, wanted) = (text("mode"), text("message"));
        let port = proxy(mode.clone());
        for _ in 0..10 {
            let fetched = mode.starts_with("fetch");
            let message = sb_rt::run(async move {
                if fetched {
                    let url = format!("https://127.0.0.1:{port}/");
                    let error = Client::global().fetch(&url, RequestInit::default()).await;
                    let Err(Thrown::Error(error)) = error else {
                        return None;
                    };
                    return error.cause.as_ref().map(ToString::to_string);
                }
                let env = |name: &str| {
                    (name == "HTTPS_PROXY").then(|| format!("http://127.0.0.1:{port}"))
                };
                let agent = env_proxy_agent(&env).unwrap();
                let socket =
                    agent.connect("origin.test".to_owned(), 443, None, TlsTrust::default());
                socket.await.err().map(|error| error.to_string())
            })
            .unwrap();
            assert_eq!(message.as_deref(), Some(wanted.as_str()), "{mode}");
        }
    }
}
