//! The original dashboard server's recorded answers (`fixtures/sb-web/W10-WEB3/record.ts`),
//! asked of this one: the same servers, the same bytes on the socket.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::rc::Rc;
use std::time::Duration;

use common::TempDir;

use sb_contracts::AppError;
use sb_contracts::core::auto_updater::UpdateCheckResult;
use sb_contracts::traits::UpdateControl;
use sb_extensions::env::ProcessEnv;
use sb_extensions::skills::World;
use sb_extensions::skills::skill_registry_client::{FetchResponse, RegistryFetch};
use sb_js::json::{self, Object, Value};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_security::channels::web::instance_authorization::{
    InstanceIdentityStoreView, set_instance_identity_store,
};
use sb_sqlite::Db;
use sb_web::dashboard::server::{
    DASHBOARD_HTML, DaemonWiring, DashboardServer, DashboardServerOptions, ExtendedServices,
};
use sb_web::dashboard::server_types::Machine;
use sb_web::dashboard::test_hooks::set_clock;

const KEPT: [&str; 10] = [
    "content-type",
    "cache-control",
    "pragma",
    "expires",
    "content-security-policy",
    "x-content-type-options",
    "x-frame-options",
    "x-xss-protection",
    "referrer-policy",
    "retry-after",
];

struct Identities(&'static str);

impl Identities {
    fn checked(&self) -> Result<(), AppError> {
        if self.0 == "broken" {
            let mut error = AppError::new("identity database is locked");
            error.name = "Error".to_owned();
            return Err(error);
        }
        Ok(())
    }
}

impl InstanceIdentityStoreView for Identities {
    fn verify(&self, id: &str, token: &str) -> Result<bool, AppError> {
        self.checked()?;
        Ok(self.0 == "shared"
            && matches!((id, token), ("p-owner", "t-owner") | ("p-guest", "t-guest")))
    }
    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        self.checked()?;
        Ok((self.0 == "shared").then(|| "p-owner".to_owned()))
    }
    fn has(&self, id: &str) -> Result<bool, AppError> {
        self.checked()?;
        Ok(self.0 == "shared" && matches!(id, "p-owner" | "p-guest"))
    }
    fn count(&self) -> Result<f64, AppError> {
        self.checked()?;
        Ok(if self.0 == "shared" { 2.0 } else { 0.0 })
    }
}

struct Updater;

#[async_trait::async_trait(?Send)]
impl UpdateControl for Updater {
    async fn request_immediate_check(&self) -> Result<UpdateCheckResult, AppError> {
        Ok(UpdateCheckResult {
            available: true,
            current_version: "1.0.0".to_owned(),
            latest_version: Some("1.0.1".into()),
            latest_revision: None,
            held_back: None,
            error: None,
        })
    }
}

struct NoRegistry;

impl RegistryFetch for NoRegistry {
    fn fetch(&self, _url: &str, _timeout_ms: f64) -> sb_rt::Task<Result<FetchResponse, String>> {
        let task = sb_rt::Task::pending();
        task.settle(Err("no network".to_owned()));
        task
    }
}

fn get<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    value.as_object().and_then(|o| o.get(name))
}

fn text(value: &Value, name: &str) -> String {
    get(value, name)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

fn list<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    get(value, name)
        .and_then(Value::as_array)
        .unwrap_or_default()
}

fn flag(value: &Value, name: &str) -> bool {
    matches!(get(value, name), Some(Value::Bool(true)))
}

/// The request's answer off a socket of its own, read on another thread.
async fn exchange(port: u16, wire: Vec<u8>, silent: bool) -> Vec<u8> {
    let client = std::thread::spawn(move || {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let wait = Duration::from_secs(if silent { 1 } else { 60 });
        socket.set_read_timeout(Some(wait)).expect("timeout");
        // A server that refuses a body may close before it is all written.
        let _ = socket.write_all(&wire);
        let mut answer = Vec::new();
        let mut chunk = [0_u8; 65_536];
        while let Ok(read) = socket.read(&mut chunk) {
            if read == 0 {
                break;
            }
            answer.extend_from_slice(&chunk[..read]);
        }
        answer
    });
    while !client.is_finished() {
        sb_rt::sleep(1.0).await;
    }
    client.join().expect("client")
}

fn find(bytes: &[u8], what: &[u8]) -> Option<usize> {
    bytes.windows(what.len()).position(|w| w == what)
}

fn dechunk(mut body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(end) = find(body, b"\r\n") {
        let size = std::str::from_utf8(&body[..end])
            .ok()
            .and_then(|t| usize::from_str_radix(t, 16).ok())
            .unwrap_or(0);
        if size == 0 {
            break;
        }
        out.extend_from_slice(&body[end + 2..end + 2 + size]);
        body = &body[end + 4 + size..];
    }
    out
}

/// Every ISO time, and the numbers of `uptime` and `startTime`, replaced as the recorder does.
fn masked(body: &str) -> String {
    let is_time = |at: &[u8]| {
        at.len() >= 24
            && at[..24]
                .iter()
                .zip(b"0000-00-00T00:00:00.000Z")
                .all(|(c, p)| {
                    if *p == b'0' {
                        c.is_ascii_digit()
                    } else {
                        c == p
                    }
                })
    };
    let bytes = body.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if is_time(&bytes[at..]) {
            out.extend_from_slice(b"<time>");
            at += 24;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    let mut out = String::from_utf8_lossy(&out).into_owned();
    let numbers = [
        "\"uptime\":",
        "\"startTime\":",
        "\"cumulativeUptimeMs\":",
        "\"firstBootTs\":",
        "\"lastActivityTs\":",
    ];
    for key in numbers {
        let mut from = 0;
        while let Some(found) = out[from..].find(key) {
            let start = from + found + key.len();
            let length = out[start..]
                .find(|c: char| !(c.is_ascii_digit() || ".e+-".contains(c)))
                .unwrap_or(out.len() - start);
            if length > 0 {
                out.replace_range(start..start + length, "<n>");
            }
            from = start;
        }
    }
    out
}

fn parse(raw: &[u8]) -> Value {
    let Some(split) = find(raw, b"\r\n\r\n") else {
        return Value::Null;
    };
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut lines = head.split("\r\n");
    let status: f64 = lines
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0.0);
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut chunked = false;
    for line in lines {
        let (name, value) = line.split_once(':').unwrap_or((line, ""));
        let (name, value) = (name.to_ascii_lowercase(), value.trim());
        chunked |= name == "transfer-encoding" && value == "chunked";
        if KEPT.contains(&name.as_str()) {
            match headers.iter_mut().find(|(n, _)| *n == name) {
                Some((_, held)) => *held = format!("{held}, {value}"),
                None => headers.push((name, value.to_owned())),
            }
        }
    }
    let body = &raw[split + 4..];
    let body = if chunked {
        dechunk(body)
    } else {
        body.to_vec()
    };
    let body = String::from_utf8_lossy(&body);
    let body = if body == *DASHBOARD_HTML {
        "<the page>".to_owned()
    } else {
        masked(&body)
    };
    let mut kept = Object::new();
    for (name, value) in headers {
        kept.insert(name, value);
    }
    let mut out = Object::new();
    out.insert("status", status);
    out.insert("headers", Value::Object(kept));
    out.insert("body", body);
    Value::Object(out)
}

/// An answer as text whose header order does not matter.
fn shown(answer: &Value) -> String {
    if matches!(answer, Value::Null) {
        return "no answer".to_owned();
    }
    let mut headers: Vec<String> = get(answer, "headers")
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(k, v)| {
                    let v = v.as_str().map(|v| v.to_string_lossy()).unwrap_or_default();
                    format!("{}: {v}", k.to_string_lossy())
                })
                .collect()
        })
        .unwrap_or_default();
    headers.sort();
    let status = get(answer, "status").and_then(Value::as_number);
    format!("{status:?} {headers:?} {}", masked(&text(answer, "body")))
}

fn server_of(setup: &Value, token: &str, credential: &str, db: &Db, home: &str) -> DashboardServer {
    let env = Rc::new(sb_log::runtime_paths::Env::default());
    let server = DashboardServer::new(DashboardServerOptions {
        port: 0,
        metrics: Rc::new(MetricsCollector::new()),
        get_memory_stats: Rc::new(|| Ok(None)),
        trusted_browser_ports: Vec::new(),
        bind_host: Some("127.0.0.1".to_owned()),
        allowed_hosts: Some(Vec::new()),
        operator_credential_file: Some(credential.to_owned()),
        dashboard_token: flag(setup, "token").then(|| token.to_owned()),
        env,
        machine: Machine {
            world: World::system(
                // The skill configuration is written under this run's own directory.
                ProcessEnv::from_entries(vec![("STRADA_HOME".to_owned(), home.to_owned())]),
                db.clone(),
            ),
            registry_fetch: Rc::new(NoRegistry),
        },
    })
    .expect("server");
    if let Some(config) = get(setup, "config").and_then(Value::as_object) {
        let config = config.clone();
        server.register_extended_services(ExtendedServices {
            config_snapshot: Some(Rc::new(move || config.clone())),
            ..ExtendedServices::default()
        });
    }
    let rate = text(setup, "webhookRate");
    if !rate.is_empty() {
        server.set_daemon_context(DaemonWiring {
            webhook_rate_limit: Some(rate),
            webhook_secret: Some("the-hook-secret".to_owned()),
            ..DaemonWiring::default()
        });
    }
    if flag(setup, "updater") {
        server.set_daemon_context(DaemonWiring {
            auto_updater: Some(Rc::new(Updater)),
            ..DaemonWiring::default()
        });
    }
    server
}

#[test]
fn the_server_answers_as_the_original_does() {
    sb_rt::run(async {
        let _ = sb_log::logger::create_logger_with_console(
            "error",
            "/dev/null",
            Box::new(std::io::sink()),
        );
        let fixture = include_str!("../../../fixtures/sb-web/W10-WEB3/cases.json");
        let fixture = json::parse(fixture).expect("fixture");
        let token = text(&fixture, "token");
        let root = TempDir::new("sb-web3-");
        let db = Db::spawn().expect("database thread");
        let mut clock = get(&fixture, "clock")
            .and_then(Value::as_number)
            .expect("clock");
        let mut wrong = Vec::new();
        for (index, recorded) in list(&fixture, "servers").iter().enumerate() {
            let name = text(recorded, "name");
            let setup = get(recorded, "setup").expect("setup");
            let identity = match text(setup, "identity").as_str() {
                "shared" => "shared",
                "broken" => "broken",
                _ => "none",
            };
            set_instance_identity_store(Some(Rc::new(Identities(identity))));
            let credential = root.join(&format!("{index}.operator.json"));
            let server = server_of(setup, &token, &credential, &db, &root.join("home"));
            server.start().await.expect("listens");
            let port = server.port();
            let written = std::fs::read_to_string(&credential).expect("credential");
            let operator = text(&json::parse(&written).expect("json"), "token");
            let fill = |t: &str| {
                t.replace("{PORT}", &port.to_string())
                    .replace("{OPERATOR}", &operator)
            };
            let sets = list(recorded, "headerSets");
            let answers = list(recorded, "answers");
            for step in list(recorded, "steps") {
                set_clock(Some(clock));
                if let Some(advance) = get(step, "advance").and_then(Value::as_number) {
                    clock += advance;
                    continue;
                }
                let number = |name: &str| {
                    get(step, name)
                        .and_then(Value::as_number)
                        .expect("an index") as usize
                };
                let (method, path) = (text(step, "method"), text(step, "path"));
                let mut head = format!("{method} {path} HTTP/1.1\r\n");
                let headers = sets[number("headers")].as_array().expect("headers");
                for pair in headers {
                    let pair = pair.as_array().expect("pair");
                    let at = |i: usize| pair[i].as_str().expect("text").to_string_lossy();
                    head.push_str(&format!("{}: {}\r\n", at(0), fill(&at(1))));
                }
                let body = get(step, "body").and_then(Value::as_str);
                let body = body.map(|b| b.to_string_lossy());
                if let Some(body) = &body {
                    head.push_str(&format!("Content-Length: {}\r\n", body.len()));
                }
                head.push_str("Connection: close\r\n\r\n");
                head.push_str(body.as_deref().unwrap_or_default());
                let raw = exchange(port, head.into_bytes(), flag(step, "silent")).await;
                let (want, got) = (shown(&answers[number("answer")]), shown(&parse(&raw)));
                if want != got {
                    let sent: String = body.unwrap_or_default().chars().take(40).collect();
                    wrong.push(format!(
                        "{name}: {method} {path} {sent} [set {}]\n  want {want}\n  got  {got}",
                        number("headers")
                    ));
                }
            }
            server.stop().await;
        }
        set_clock(None);
        let total = wrong.len();
        wrong.truncate(25);
        assert!(wrong.is_empty(), "{total} differ\n{}", wrong.join("\n"));
    })
    .expect("runtime");
}
