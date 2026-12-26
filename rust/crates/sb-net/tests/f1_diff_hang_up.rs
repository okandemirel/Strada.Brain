//! A proxy that hangs up right after its 200: which of its two texts the agent's request fails
//! with, by when the end comes. `fixtures/sb-net/F1-DIFF/record-hang-up.ts` recorded them from the
//! original, forty times each with the same answer, and with them what a connection that is reset
//! during the handshake gives the agent and `fetch`.

#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::time::Duration;

use sb_js::json::{self, Value};
use sb_net::common::env_proxy::env_proxy_agent;
use sb_net::net::{Client, Fetch as _, RequestInit, Thrown, TlsTrust};

/// Ends the connection with a reset. The standard library cannot ask for one, tokio can.
fn reset(socket: TcpStream) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    socket.set_nonblocking(true).unwrap();
    let socket = tokio::net::TcpStream::from_std(socket).unwrap();
    socket.set_zero_linger().unwrap();
}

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
                let _ = socket.read(&mut data);
                reset(socket);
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

/// The message, and where the error has them its `syscall` and whether its `errno` is negative.
fn said(error: &Thrown) -> (String, Option<(String, bool)>) {
    let system = match error {
        Thrown::Error(info) => info.syscall.as_ref().map(|syscall| {
            let negative = info.errno.is_some_and(|errno| errno < 0.0);
            (syscall.to_string_lossy(), negative)
        }),
        _ => None,
    };
    (error.to_string(), system)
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
                    return error.cause.as_ref().map(said);
                }
                let env = |name: &str| {
                    (name == "HTTPS_PROXY").then(|| format!("http://127.0.0.1:{port}"))
                };
                let agent = env_proxy_agent(&env).unwrap();
                let socket =
                    agent.connect("origin.test".to_owned(), 443, None, TlsTrust::default());
                socket.await.err().map(|error| said(&error))
            })
            .unwrap();
            let (message, system) = message.unwrap();
            assert_eq!(message, wanted, "{mode}");
            if let Some(expected) = case.get("syscall") {
                // The number differs between systems.
                let expected = expected.as_str().map(|text| text.to_string_lossy());
                assert_eq!(system, expected.map(|syscall| (syscall, true)), "{mode}");
            }
        }
    }
}
