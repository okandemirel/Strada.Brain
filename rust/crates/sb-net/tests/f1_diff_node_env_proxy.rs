//! Where `fetch` goes when Node starts with `NODE_USE_ENV_PROXY=1`, against what Node 26 did
//! (`record-node-env-proxy.ts`).

#![allow(clippy::unwrap_used)]

mod stub;

use std::cell::RefCell;
use std::net::SocketAddr;
use std::rc::Rc;

use sb_js::json::{Value, parse};
use sb_net::common::env_proxy::{install_env_proxy, use_node_env_proxy};
use sb_net::net::{Client, Fetch, RequestInit};
use sb_security::security::browser_security::{ResolvedAddress, TargetResolver};
use stub::{on_real_timers, settled};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn fixture() -> &'static str {
    sb_replay::fixture_str!("sb-net/F1-DIFF/node-env-proxy.json")
}

type Seen = Rc<RefCell<Vec<String>>>;

/// The recorder's server: notes the request line and answers its own name.
async fn serve(name: &'static str, seen: Seen) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    sb_rt::detach("accept", async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let seen = seen.clone();
            sb_rt::detach("answer", async move {
                let mut data = [0u8; 4096];
                let n = socket.read(&mut data).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&data[..n]).into_owned();
                let line = head.split("\r\n").next().unwrap_or_default();
                let auth = head
                    .split("\r\n")
                    .find_map(|l| l.strip_prefix("proxy-authorization: "))
                    .map_or(String::new(), |a| format!(" auth={a}"));
                seen.borrow_mut().push(format!("{name} {line}{auth}"));
                let reply = if line.starts_with("CONNECT ") {
                    "HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n".to_owned()
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{name}",
                        sb_js::len16(name)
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

/// Knows loopback and no other name: a request that leaves no proxy in between fails.
fn resolver() -> TargetResolver {
    Rc::new(|host: &str| {
        let loopback = matches!(host, "127.0.0.1" | "localhost");
        settled(if loopback {
            Ok(vec![ResolvedAddress {
                address: SocketAddr::from(([127, 0, 0, 1], 0)).ip().to_string(),
                family: 4,
            }])
        } else {
            Err(sb_contracts::AppError::new("no such name"))
        })
    })
}

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap().to_string()
}

#[test]
fn fetch_goes_where_node_sent_it() {
    on_real_timers(async {
        let seen: Seen = Seen::default();
        let ports = [
            ("{A}", serve("A", seen.clone()).await),
            ("{B}", serve("B", seen.clone()).await),
            ("{D}", serve("D", seen.clone()).await),
        ];
        let fill = |t: String| {
            ports
                .iter()
                .fold(t, |t, (name, port)| t.replace(name, &port.to_string()))
        };
        let client = Client::global_with(Default::default(), Some(resolver()));
        let cases = parse(fixture()).unwrap();
        let mut wrong = Vec::new();
        for case in cases.as_array().unwrap() {
            let vars: Vec<(String, String)> = case
                .get("env")
                .and_then(Value::as_object)
                .unwrap()
                .iter()
                .map(|(k, v)| (k.to_string(), fill(v.as_str().unwrap().to_string())))
                .collect();
            let env = |name: &str| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
            // The order of a start: Node's own switch, then the product's.
            use_node_env_proxy(&env);
            install_env_proxy(&env);
            seen.borrow_mut().clear();
            let response = client
                .fetch(&fill(text(case, "url")), RequestInit::default())
                .await;
            let result = match response {
                Ok(response) => match response.text().await {
                    Ok(body) => body.to_string(),
                    Err(_) => "failed".to_owned(),
                },
                Err(_) => "failed".to_owned(),
            };
            // A process that did not start answered nothing and reached nobody.
            let exited = text(case, "kind") == "exit";
            let expected = if exited {
                "failed".to_owned()
            } else {
                text(case, "result")
            };
            let reached: Vec<String> = case
                .get("seen")
                .and_then(Value::as_array)
                .unwrap()
                .iter()
                .map(|l| fill(l.as_str().unwrap().to_string()))
                .collect();
            if result != expected || *seen.borrow() != reached {
                wrong.push(format!("{vars:?}: {result} {:?}", seen.borrow()));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));

        // A value Node would not start with: nothing is sent, not even to loopback.
        let broken = [("NODE_USE_ENV_PROXY", "1"), ("HTTP_PROXY", "http://[")];
        use_node_env_proxy(&|name| {
            let found = broken.iter().find(|(k, _)| *k == name);
            found.map(|(_, v)| (*v).to_owned())
        });
        seen.borrow_mut().clear();
        let url = fill("http://127.0.0.1:{D}/x".to_owned());
        assert!(client.fetch(&url, RequestInit::default()).await.is_err());
        assert!(seen.borrow().is_empty());
    });
}

/// Run only by the test below, in a process of its own.
#[test]
#[ignore = "the child of a_process_started_with_the_switch_uses_the_proxy"]
fn started_with_the_switch() {
    on_real_timers(async {
        let client = Client::global_with(Default::default(), Some(resolver()));
        let response = client
            .fetch("http://target.test/x", RequestInit::default())
            .await
            .unwrap();
        assert_eq!(response.text().await.unwrap().to_string(), "A");
    });
}

#[test]
fn a_process_started_with_the_switch_uses_the_proxy() {
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = proxy.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut socket, _) = proxy.accept().unwrap();
        let _ = std::io::Read::read(&mut socket, &mut [0u8; 4096]);
        let reply = b"HTTP/1.1 200 OK\r\ncontent-length: 1\r\nconnection: close\r\n\r\nA";
        let _ = std::io::Write::write_all(&mut socket, reply);
    });
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "started_with_the_switch", "--ignored"])
        .env_clear()
        .env("NODE_USE_ENV_PROXY", "1")
        .env("HTTP_PROXY", format!("http://{address}"))
        // Windows opens no socket without it.
        .envs(std::env::var_os("SystemRoot").map(|root| ("SystemRoot", root)))
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
}
