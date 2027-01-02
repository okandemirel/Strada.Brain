//! A host none of whose addresses takes a connection, each failing its own way, against what
//! `fixtures/sb-net/W12-NET1/refused.ts` saw of the installed Bolt libraries. Linux only: there
//! connecting to a multicast or broadcast address is `ENETUNREACH`, and a listener whose queue
//! is full drops what comes, which is how `ETIMEDOUT` is made.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::net::IpAddr;
use std::rc::Rc;

use sb_channels::channels::slack::bolt::app::{App, Environment};
use sb_channels::channels::slack::bolt::console::test_hooks as console;
use sb_channels::channels::slack::bolt::dial::test_hooks as dial;
use sb_channels::channels::slack::bolt::web::{
    HttpTransport, RetryPolicy, WebClient, WebClientOptions,
};
use sb_channels::channels::slack::bolt::{Ack, AppOptions, BoltApp as _, WebApi as _};
use sb_rt::{sleep, start};
use serde_json::Value;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

/// A Web API that hands out `socket` as the socket's URL.
async fn fake_slack(socket: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    sb_rt::detach("fake slack", async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return Ok(());
            };
            let socket = socket.clone();
            sb_rt::detach("fake connection", async move {
                let mut chunk = [0; 4096];
                while let Ok(count @ 1..) = stream.read(&mut chunk).await {
                    let head = String::from_utf8_lossy(&chunk[..count]).into_owned();
                    let body = if head.contains("apps.connections.open") {
                        format!(r#"{{"ok":true,"url":"{socket}"}}"#)
                    } else {
                        r#"{"ok":true,"user_id":"U0","bot_id":"B1"}"#.to_owned()
                    };
                    let answer = format!(
                        "HTTP/1.1 200 X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                        sb_js::len16(&body)
                    );
                    if stream.write_all(answer.as_bytes()).await.is_err() {
                        break;
                    }
                }
                Ok(())
            });
        }
    });
    format!("http://127.0.0.1:{port}/api/")
}

type Names = HashMap<String, Vec<IpAddr>>;

fn app(api_url: String, names: &Names, socket_mode: bool) -> App {
    let options = AppOptions {
        token: "invented".to_owned(),
        signing_secret: "invented".to_owned(),
        app_token: Some("invented".to_owned()),
        socket_mode,
        port: None,
        agent: None,
    };
    let mut environment = Environment::process(Rc::new(|| 0.5));
    environment.api_url = api_url;
    let transport = Rc::new(HttpTransport::resolving(names.clone()).unwrap());
    App::new(options, &environment, transport).unwrap()
}

/// A listener on `address` that accepts nothing, with its queue filled.
fn full(address: &str) -> std::io::Result<(tokio::net::TcpListener, Vec<std::net::TcpStream>)> {
    let address: std::net::SocketAddr = address.parse().unwrap();
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.bind(address)?;
    let listener = socket.listen(0)?;
    let wait = std::time::Duration::from_millis(100);
    let queued = (0..3)
        .filter_map(|_| std::net::TcpStream::connect_timeout(&address, wait).ok())
        .collect();
    Ok((listener, queued))
}

async fn play(case: Value) {
    let host = case["host"].as_str().unwrap();
    let addresses: Vec<IpAddr> = case["addresses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().parse().unwrap())
        .collect();
    let names: Names = [(host.to_owned(), addresses.clone())].into();
    // The Web API.
    let client = WebClient::new(
        "invented",
        None,
        WebClientOptions {
            base_url: format!("http://{host}:1/api/"),
            retry: RetryPolicy {
                retries: 0,
                factor: 1.0,
                randomize: false,
                min_timeout: 0.0,
            },
            transport: Rc::new(HttpTransport::resolving(names.clone()).unwrap()),
            random: Rc::new(|| 0.5),
        },
    );
    let told = client.call("auth.test", sb_js::json::Value::Undefined);
    let told = told.await.unwrap_err().message;
    assert_eq!(told, case["web"].as_str().unwrap(), "{host}: the Web API");

    // `respond`.
    let api = fake_slack(String::new()).await;
    let responding = app(api, &names, false);
    let told = Rc::new(std::cell::RefCell::new(String::new()));
    let heard = told.clone();
    responding.command(
        "/brain",
        Rc::new(move |args| {
            let heard = heard.clone();
            Box::pin(async move {
                (args.ack)(sb_js::json::Value::Undefined).await?;
                let message = sb_js::json::Value::from("hi");
                *heard.borrow_mut() = match (args.respond)(message).await {
                    Ok(()) => "ok".to_owned(),
                    Err(error) => format!("err {}", error.message),
                };
                Ok(())
            })
        }),
    );
    let body = serde_json::json!({
        "command": "/brain", "channel_id": "C1", "response_url": format!("http://{host}:1/a"),
    });
    let ack: Ack = Rc::new(|_| start(async { Ok(()) }));
    let body = sb_js::json::parse(&body.to_string()).unwrap();
    responding.process(body, ack).await.unwrap();
    assert_eq!(*told.borrow(), case["respond"].as_str().unwrap(), "{host}");

    // Socket Mode.
    dial::resolve(host, addresses);
    let api = fake_slack(format!("ws://{host}:1/socket")).await;
    console::capture();
    let socket = app(api, &names, true);
    drop(socket.start(None));
    sleep(1_500.0).await;
    socket.stop_receiver();
    let lines: Vec<String> = console::taken()
        .into_iter()
        .map(|(_, line)| line)
        .filter(|line| line.contains("WebSocket"))
        .take(2)
        .collect();
    let expected: Vec<String> = case["socket"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        // The capture numbers loggers anew; the client is made first, then its socket.
        .map(|(at, line)| {
            let line = line.as_str().unwrap();
            line.replace(
                ":{n} WebSocket",
                if at == 0 {
                    ":1 WebSocket"
                } else {
                    ":0 WebSocket"
                },
            )
        })
        .collect();
    assert_eq!(lines, expected, "{host}: the socket");
}

#[test]
fn each_address_s_failure_is_named_as_node_names_it() {
    let cases: Vec<Value> =
        serde_json::from_str(sb_replay::fixture_str!("sb-net/W12-NET1/refused.json")).unwrap();
    for case in cases {
        sb_rt::run(async move {
            // Port 1 takes root; without it the case cannot be made.
            let held = (case["host"] == "slow.invalid").then(|| full("127.0.0.3:1"));
            if let Some(Err(error)) = &held {
                eprintln!("slow.invalid skipped: port 1 of 127.0.0.3: {error}");
                return;
            }
            play(case).await;
            drop(held);
        })
        .unwrap();
    }
}
