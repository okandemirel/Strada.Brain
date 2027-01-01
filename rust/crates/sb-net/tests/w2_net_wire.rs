//! The bytes on the wire and what is made of the answers, recorded from the original against
//! servers on 127.0.0.1 by `rust/fixtures/sb-net/record-wire.ts`: `wire.json` while the port
//! was written, `wire-heldout.json` with another seed afterwards, `wire-edges.json` with the
//! cases of `wire-edges.ts`. `SB_NET_W2_NET_WIRE` replays one more file.
//!
//! One test: the environment's proxy and the logger are the process's.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use sb_contracts::AppError;
use sb_js::json::{self, Object, Value};
use sb_js::whatwg_url::parse_url;
use sb_js::{JsString, to_lower_case};
use sb_net::common::env_proxy as proxy;
use sb_net::common::fetch_with_retry::{FetchWithRetryOptions, fetch_with_retry};
use sb_net::net::{Client, Fetch, RequestInit, Response, SocketTransport, Thrown, TlsTrust};
use sb_replay::{Case, Outcome, object};
use sb_rt::{AbortSignal, Task, run};
use sb_security::security::browser_security::{
    FetchBody, FetchRequest, PinnedLookup, PinnedTransport, ResolvedAddress, ResolvedTarget,
    TargetResolver,
};
use support::{Certificates, Reply, Server, Servers};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

static UNDEFINED: Value = Value::Undefined;

fn s(text: impl AsRef<str>) -> Value {
    Value::String(JsString::from(text.as_ref()))
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&UNDEFINED)
}

fn opt_text(value: &Value, key: &str) -> Option<String> {
    field(value, key).as_str().map(JsString::to_string_lossy)
}

fn text(value: &Value, key: &str) -> String {
    opt_text(value, key).unwrap_or_default()
}

fn flag(value: &Value, key: &str) -> bool {
    matches!(field(value, key), Value::Bool(true))
}

fn items(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items.to_vec(),
        _ => Vec::new(),
    }
}

fn entries(value: &Value) -> Vec<(String, Value)> {
    match value {
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), v.clone()))
            .collect(),
        _ => Vec::new(),
    }
}

/// A byte string: one character a byte.
fn latin1(text: &str) -> Vec<u8> {
    text.chars().map(|c| c as u8).collect()
}

fn from_latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|b| char::from(*b)).collect()
}

fn server(spec: &Value) -> Server {
    Server {
        kind: text(spec, "kind"),
        secure: flag(spec, "secure"),
        replies: items(field(spec, "replies"))
            .iter()
            .map(|reply| Reply {
                send: opt_text(reply, "send").map(|t| latin1(&t)),
                close: flag(reply, "close"),
            })
            .collect(),
    }
}

fn resolver() -> TargetResolver {
    Rc::new(|host: &str| {
        let task = Task::pending();
        task.settle(if host.ends_with(".invalid") {
            let mut error = AppError::new(format!("getaddrinfo ENOTFOUND {host}"));
            error.code = Some("ENOTFOUND".to_owned());
            Err(error)
        } else {
            Ok(vec![ResolvedAddress {
                address: "127.0.0.1".to_owned(),
                family: 4,
            }])
        });
        task
    })
}

fn error_value(error: &Thrown, depth: u8) -> Value {
    let Thrown::Error(info) = error else {
        return object([("value", s(error.to_string()))]);
    };
    let mut o = Object::new();
    o.insert("name", info.name.as_str());
    o.insert("message", Value::String(info.message.clone()));
    if let Some(code) = &info.code {
        o.insert("code", code.clone());
    }
    if let Some(errno) = info.errno {
        o.insert("errno", errno);
    }
    if let Some(syscall) = &info.syscall {
        o.insert("syscall", syscall.clone());
    }
    if let Some(hostname) = &info.hostname {
        o.insert("hostname", hostname.clone());
    }
    if let Some(cause) = info.cause.as_ref().filter(|_| depth < 4) {
        o.insert("cause", error_value(cause, depth + 1));
    }
    Value::Object(o)
}

/// The response as the recorder wrote it; `new Headers` iterates by name, each name once but
/// for `set-cookie`.
async fn response_value(response: Response) -> Value {
    let mut listed: Vec<(String, String)> = Vec::new();
    for (name, value) in response.headers.iter() {
        let name = to_lower_case(name);
        match listed
            .iter_mut()
            .find(|(n, _)| *n == name && n != "set-cookie")
        {
            Some((_, all)) => {
                all.push_str(if name == "cookie" { "; " } else { ", " });
                all.push_str(value);
            }
            None => listed.push((name, value.to_owned())),
        }
    }
    listed.sort_by(|a, b| a.0.cmp(&b.0));
    let mut o = Object::new();
    o.insert("status", response.status);
    o.insert("statusText", response.status_text.as_str());
    let headers = listed
        .iter()
        .map(|(n, v)| Value::Array(vec![s(n), s(v)]))
        .collect();
    o.insert("headers", Value::Array(headers));
    o.insert("url", response.url.as_str());
    o.insert("redirected", response.redirected);
    if response.body.is_none() {
        o.insert("body", Value::Null);
    } else {
        let (key, value) = match response.array_buffer().await {
            Ok(bytes) => ("body", s(from_latin1(&bytes))),
            Err(error) => ("bodyError", error_value(&error, 0)),
        };
        o.insert(key, value);
    }
    Value::Object(o)
}

fn init_of(step: &Value, headers: &[(String, String)]) -> RequestInit {
    let timeout = match field(step, "timeout") {
        Value::Number(ms) => *ms,
        _ => 5000.0,
    };
    RequestInit {
        method: opt_text(step, "method"),
        headers: headers.to_vec(),
        body: opt_text(step, "body").map(|body| {
            if flag(step, "bytes") {
                FetchBody::Bytes(latin1(&body).into())
            } else {
                FetchBody::Text(body)
            }
        }),
        // As the recorder's.
        signal: AbortSignal::timeout(timeout).ok(),
        manual_redirect: text(step, "redirect") == "manual",
    }
}

/// `pinnedDispatcher` and `undici.fetch`, the way `fetchWithPolicy` calls them.
async fn pinned(
    transport: Rc<SocketTransport>,
    url: String,
    step: Value,
    headers: Vec<(String, String)>,
) -> Value {
    let parsed = parse_url(&url, None);
    let hostname = parsed
        .as_ref()
        .map(|u| u.hostname.clone())
        .unwrap_or_default();
    // `new URL(url)` in the recorder throws first.
    let Some(parsed) = parsed else {
        return object([(
            "error",
            object([
                ("name", s("TypeError")),
                ("message", s("Invalid URL")),
                ("code", s("ERR_INVALID_URL")),
            ]),
        )]);
    };
    let dispatcher = transport.agent(PinnedLookup::new(&ResolvedTarget {
        url: parsed,
        hostname,
        addresses: vec![ResolvedAddress {
            address: "127.0.0.1".to_owned(),
            family: 4,
        }],
    }));
    let init = init_of(&step, &[]);
    let mut record = Object::new();
    for (name, value) in &headers {
        record.insert(name.as_str(), value.as_str());
    }
    let request = FetchRequest {
        signal: init.signal,
        method: init.method.unwrap_or_else(|| "GET".to_owned()),
        headers: record,
        body: init.body,
        redirect: if init.manual_redirect {
            "manual"
        } else {
            "follow"
        },
        dispatcher: dispatcher.clone(),
    };
    let result = match transport.fetch(&url, request).await {
        Ok(got) => {
            let response = got
                .source
                .and_then(|source| source.downcast::<Response>().ok())
                .expect("the transport's own response");
            response_value(Response::clone(&response)).await
        }
        Err(error) => {
            let mut o = Object::new();
            o.insert("name", error.name.as_str());
            o.insert("message", error.message.as_str());
            if let Some(code) = &error.code {
                o.insert("code", code.as_str());
            }
            object([("error", Value::Object(o))])
        }
    };
    let _ = dispatcher.destroy().await;
    result
}

/// What `https.request` over the agent does with the socket it is handed.
async fn through_agent(agent: &proxy::EnvProxyAgent, url: &str, trust: TlsTrust) -> Value {
    let url = parse_url(url, None).unwrap();
    let port: u16 = url.port.parse().unwrap_or(443);
    let failed = |name: &str, message: String| {
        object([(
            "error",
            object([("name", s(name)), ("message", s(message))]),
        )])
    };
    let socket = match agent
        .connect(url.hostname.clone(), port, Some(resolver()), trust)
        .await
    {
        Ok(socket) => socket,
        Err(error) => return failed(error.name(), error.to_string()),
    };
    let request = format!(
        "GET / HTTP/1.1\r\nHost: {}\r\nConnection: keep-alive\r\n\r\n",
        url.host
    );
    #[allow(clippy::await_holding_refcell_ref)]
    let status = async {
        let mut io = socket.borrow_mut();
        io.write_all(request.as_bytes()).await?;
        io.flush().await?;
        let mut head = [0; 12];
        io.read_exact(&mut head).await?;
        Ok::<_, std::io::Error>(String::from_utf8_lossy(&head[9..]).parse::<f64>().unwrap())
    };
    match status.await {
        Ok(status) => object([("status", Value::Number(status))]),
        Err(error) => failed("Error", error.to_string()),
    }
}

fn mask(value: &Value, ports: &[(String, u16)]) -> Value {
    match value {
        Value::String(text) => {
            let mut text = text.to_string_lossy();
            for (name, port) in ports {
                text = text.replace(&port.to_string(), &format!("{{{name}}}"));
            }
            s(text)
        }
        Value::Array(list) => Value::Array(list.iter().map(|v| mask(v, ports)).collect()),
        Value::Object(o) => {
            Value::Object(o.iter().map(|(k, v)| (k.clone(), mask(v, ports))).collect())
        }
        other => other.clone(),
    }
}

fn replay_case(certificates: &Certificates, spec: &Value) -> Value {
    let servers = Servers::start(
        certificates,
        entries(field(spec, "servers"))
            .iter()
            .map(|(name, spec)| (name.clone(), server(spec)))
            .collect(),
    );
    let ports = servers.ports();
    let fill = {
        let ports = ports.clone();
        move |text: &str| {
            let mut text = text.to_owned();
            for (name, port) in &ports {
                text = text.replace(&format!("{{{name}}}"), &port.to_string());
            }
            text
        }
    };
    let env: HashMap<String, String> = entries(field(spec, "env"))
        .iter()
        .map(|(k, v)| (k.clone(), fill(&v.as_str().unwrap().to_string_lossy())))
        .collect();
    let client_kind = text(spec, "client");
    let steps = items(field(spec, "steps"));
    let trust = TlsTrust {
        extra_roots: vec![certificates.root.clone()],
    };
    let results = run(async move {
        let read = |name: &str| env.get(name).cloned();
        if !env.is_empty() && client_kind == "global" {
            proxy::install_env_proxy(&read);
        }
        let agent = (client_kind == "agent").then(|| proxy::env_proxy_agent(&read));
        let global = Client::global_with(trust.clone(), Some(resolver()));
        let transport = Rc::new(SocketTransport::new(trust.clone()));
        let mut results = Vec::new();
        for step in steps {
            // As the recorder waits.
            if !results.is_empty() {
                sb_rt::sleep(20.0).await;
            }
            let url = fill(&text(&step, "url"));
            let headers: Vec<(String, String)> = items(field(&step, "headers"))
                .iter()
                .map(|pair| {
                    let pair = items(pair);
                    let part = |i: usize| pair[i].as_str().unwrap().to_string_lossy();
                    (part(0), fill(&part(1)))
                })
                .collect();
            results.push(match client_kind.as_str() {
                "pinned" => pinned(transport.clone(), url, step, headers).await,
                "agent" => match agent.as_ref().and_then(Option::as_ref) {
                    Some(agent) => through_agent(agent, &url, trust.clone()).await,
                    None => object([("error", s("no agent"))]),
                },
                "retry" => {
                    let options = FetchWithRetryOptions {
                        max_retries: Some(0.0),
                        network_max_retries: Some(0.0),
                        return_final_response: true,
                        ..FetchWithRetryOptions::default()
                    };
                    let init = init_of(&step, &headers);
                    let sent = fetch_with_retry(Rc::new(global.clone()), url, init, options);
                    match sent.await {
                        Ok(response) => response_value(response).await,
                        Err(error) => object([("error", error_value(&error, 0))]),
                    }
                }
                _ => match global.fetch(&url, init_of(&step, &headers)).await {
                    Ok(response) => response_value(response).await,
                    Err(error) => object([("error", error_value(&error, 0))]),
                },
            });
        }
        proxy::reset_global_dispatcher();
        Value::Array(results)
    })
    .unwrap();
    let seen = servers
        .stop()
        .into_iter()
        .map(|(name, connection, bytes)| {
            Value::Array(vec![
                s(name),
                Value::Number(f64::from(connection)),
                s(from_latin1(&bytes)),
            ])
        })
        .collect();
    mask(
        &object([("seen", Value::Array(seen)), ("results", results)]),
        &ports,
    )
}

/// Whether a pinned request of the case goes to the refused name without a port.
fn asks_port_80(input: &Value) -> bool {
    let pinned = input.get("client").and_then(Value::as_str);
    pinned.is_some_and(|c| c.to_string_lossy() == "pinned")
        && json::stringify(input).is_ok_and(|s| s.contains(r#""url":"http://nope.invalid/""#))
}

/// How many cases run at once. A case spends its time waiting for its own servers, on its own
/// thread, ports and dispatchers.
const AT_ONCE: usize = 8;

/// What each case of the fixture gives, in the fixture's order.
fn replay_side_by_side(certificates: &Certificates, cases: &[Case]) -> Vec<Value> {
    let next = AtomicUsize::new(0);
    let answers: Vec<OnceLock<Value>> = cases.iter().map(|_| OnceLock::new()).collect();
    std::thread::scope(|scope| {
        for _ in 0..AT_ONCE {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some((case, answer)) = cases.get(at).zip(answers.get(at)) else {
                        break;
                    };
                    let _ = answer.set(replay_case(certificates, &case.input));
                }
            });
        }
    });
    answers
        .into_iter()
        .map(|answer| answer.into_inner().expect("an answer"))
        .collect()
}

/// `ECONNREFUSED` as libuv numbers it on Windows.
fn as_windows_errno(case: &mut Case) {
    let Outcome::Ok(recorded) = &case.expect else {
        return;
    };
    let text = sb_js::json::stringify(recorded).unwrap();
    if text.contains("\"errno\":-111") {
        let text = text.replace("\"errno\":-111", "\"errno\":-4078");
        case.expect = Outcome::Ok(sb_js::json::parse(&text).unwrap());
    }
}

/// The `message` of a connection to port 0 refused on Linux: Node names no port that is 0, so no
/// other refusal reads so.
const PORT_0_REFUSED: &str = "connect ECONNREFUSED 127.0.0.1";

/// Windows refuses port 0 before anything is asked of it: `WSAEADDRNOTAVAIL`, which libuv numbers
/// -4090. That error of the recording, and no other, is read so.
fn port_0_on_windows(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::from(items.iter().map(port_0_on_windows).collect::<Vec<_>>()),
        Value::Object(members) => {
            let refused = value
                .get("message")
                .and_then(Value::as_str)
                .is_some_and(|m| m.to_string_lossy() == PORT_0_REFUSED);
            let mut out = Object::new();
            for (key, member) in members.iter() {
                let member = match key.to_string_lossy().as_str() {
                    "message" if refused => s("connect EADDRNOTAVAIL 127.0.0.1"),
                    "code" if refused => s("EADDRNOTAVAIL"),
                    "errno" if refused => Value::from(-4090.0),
                    _ => port_0_on_windows(member),
                };
                out.insert(key.clone(), member);
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

#[test]
fn replays_the_recorded_wire_cases() {
    let certificates = Certificates::new();
    let dir = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("error", &format!("{}/wire.log", dir.path())).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-net");
    let mut files = vec![
        fixtures.join("wire.json"),
        fixtures.join("wire-heldout.json"),
        fixtures.join("wire-edges.json"),
    ];
    if let Some(extra) = std::env::var_os("SB_NET_W2_NET_WIRE") {
        files.push(extra.into());
    }
    for file in files {
        if !sb_replay::exists(&file) {
            continue;
        }
        let mut cases = sb_replay::load_here(&file).expect("the fixture");
        // Left out on Windows where this machine has a server on port 80, as GitHub's runners
        // do: these were recorded with nothing there, and the pinned address is 127.0.0.1.
        if cfg!(windows) && std::net::TcpStream::connect("127.0.0.1:80").is_ok() {
            cases.retain(|case| !asks_port_80(&case.input));
        }
        // A refused connection's `errno` is this system's: Node on Windows gives libuv's own.
        if cfg!(windows) {
            cases.iter_mut().for_each(as_windows_errno);
            for case in &mut cases {
                if let Outcome::Ok(recorded) = &case.expect {
                    case.expect = Outcome::Ok(port_0_on_windows(recorded));
                }
            }
        }
        assert!(!cases.is_empty(), "{}: no cases", file.display());
        let mut answers = replay_side_by_side(&certificates, &cases).into_iter();
        let answers: Vec<Value> = answers.by_ref().collect();
        let mut given = answers.iter();
        let report = sb_replay::replay(&cases, |_: &Case| {
            Outcome::Ok(given.next().expect("one answer a case").clone())
        });
        // The report shows the first difference; every case that differs is named.
        let differ: Vec<&str> = cases
            .iter()
            .zip(&answers)
            .filter(|(case, answer)| {
                let one = std::slice::from_ref(*case);
                sb_replay::replay(one, |_: &Case| Outcome::Ok((*answer).clone())).failed > 0
            })
            .map(|(case, _)| case.name.as_str())
            .collect();
        assert!(
            report.failed == 0,
            "{}: {report}\ndiffer: {differ:?}",
            file.display()
        );
    }
}
