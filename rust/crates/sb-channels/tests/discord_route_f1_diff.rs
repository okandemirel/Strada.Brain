//! Which way the REST client goes once the proxy variables have been read, and what it says where no
//! connection is made: what `fixtures/sb-channels/F1-DIFF/discord-route.ts` saw of the installed
//! `@discordjs/rest`.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_channels::channels::discord::twilight::RestUnderTest;
use sb_contracts::AppError;
use sb_net::common::env_proxy::{install_env_proxy, use_node_env_proxy};
use sb_rt::{detach, start};
use sb_security::security::browser_security::{ResolvedAddress, TargetResolver};
use serde_json::Value;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

type Seen = Rc<RefCell<Vec<String>>>;

/// Notes the request line and answers its own name; refuses every tunnel.
async fn serve(name: &'static str, seen: Seen) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    detach("accept", async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let seen = seen.clone();
            detach("answer", async move {
                let mut data = [0; 4096];
                let count = socket.read(&mut data).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&data[..count]).into_owned();
                let line = head.lines().next().unwrap_or_default();
                let auth = head
                    .lines()
                    .find_map(|l| l.strip_prefix("proxy-authorization: "))
                    .map_or(String::new(), |a| format!(" auth={a}"));
                seen.borrow_mut().push(format!("{name} {line}{auth}"));
                let reply = if line.starts_with("CONNECT ") {
                    "HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n".to_owned()
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 10\r\n\
                         connection: close\r\n\r\n{{\"id\":\"{name}\"}}"
                    )
                };
                let _ = socket.write_all(reply.as_bytes()).await;
                Ok(())
            });
        }
        Ok(())
    });
    port
}

/// Knows the names of the recording and no other.
fn resolver(names: Value) -> TargetResolver {
    Rc::new(move |host: &str| {
        let found = names[host].as_array().map(|addresses| {
            let resolved = addresses.iter().map(|address| ResolvedAddress {
                address: address.as_str().unwrap().to_owned(),
                family: 4,
            });
            resolved.collect()
        });
        let found = found.ok_or_else(|| {
            let mut error = AppError::new(format!("getaddrinfo ENOTFOUND {host}"));
            error.code = Some("ENOTFOUND".to_owned());
            error
        });
        start(async move { found })
    })
}

/// Plays the cases that `wanted` takes.
fn same(wanted: impl Fn(&Value) -> bool + 'static) {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../../fixtures/sb-channels/F1-DIFF/discord-route.json"
    ))
    .unwrap();
    let cases: Vec<Value> = cases.into_iter().filter(wanted).collect();
    assert!(!cases.is_empty());
    sb_rt::run(async move {
        let seen = Seen::default();
        let ports = [
            ("{A}", serve("A", seen.clone()).await),
            ("{B}", serve("B", seen.clone()).await),
            ("{D}", serve("D", seen.clone()).await),
        ];
        let fill = |text: &str| {
            let fill = |t: String, (name, port): &(&str, u16)| t.replace(name, &port.to_string());
            ports.iter().fold(text.to_owned(), fill)
        };
        for case in cases {
            use_node_env_proxy(&|_| None);
            install_env_proxy(&|name| case["env"][name].as_str().map(fill));
            seen.borrow_mut().clear();
            let api = fill(case["api"].as_str().unwrap());
            let rest = RestUnderTest::at("tok", &api, resolver(case["names"].clone()));
            let told = match rest.request("GET", "/gateway/bot", None, true).await {
                Ok(value) => {
                    let id = value.get("id").and_then(sb_js::json::Value::as_str);
                    format!("ok {}", id.unwrap())
                }
                Err(error) => format!("err {}: {}", error.name, error.message),
            };
            let of = format!("{} to {}", case["env"], case["api"]);
            assert_eq!(told, fill(case["told"].as_str().unwrap()), "{of}");
            let expected = case["seen"].as_array().unwrap().iter();
            let expected: Vec<String> = expected.map(|l| fill(l.as_str().unwrap())).collect();
            assert_eq!(*seen.borrow(), expected, "{of}");
        }
    })
    .unwrap();
}

fn to_two_addresses(case: &Value) -> bool {
    case["told"] == "err AggregateError: "
}

#[test]
fn the_rest_client_goes_through_the_proxy_the_environment_names() {
    same(|case| !case["seen"].as_array().unwrap().is_empty());
}

#[test]
fn a_connection_that_is_not_made_is_told_in_node_s_words() {
    same(|case| case["seen"].as_array().unwrap().is_empty() && !to_two_addresses(case));
}

/// 127.0.0.2 is an address of the loopback interface on Linux only.
#[cfg(target_os = "linux")]
#[test]
fn a_name_refused_at_each_address_is_told_without_words() {
    same(to_two_addresses);
}
