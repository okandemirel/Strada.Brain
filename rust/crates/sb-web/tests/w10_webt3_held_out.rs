//! The original dashboard server's recorded answers to requests given byte by byte
//! (`fixtures/sb-web/W10-WEBT3/record-held-out.ts`), asked of this one: whole response heads,
//! the calls the services and the identity store get, the log lines, the databases and the
//! operator credential's file.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
#[allow(dead_code)]
mod w10_web3_held_out_support;
mod w10_web3_server_support;

use std::cell::RefCell;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::rc::Rc;
use std::time::Duration;

use common::TempDir;
use sb_budget::budget::unified_budget_manager::{BudgetProcessOptions, UnifiedBudgetManager};
use sb_budget::daemon::budget::budget_tracker::BudgetTracker;
use sb_contracts::AppError;
use sb_daemon::daemon::resilience::circuit_breaker::CircuitBreaker;
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_extensions::env::ProcessEnv;
use sb_extensions::skills::World;
use sb_js::json::{self, Value};
use sb_log::Logger;
use sb_memory::memory::unified::user_profile_store::UserProfileStore;
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_security::channels::web::instance_authorization::{
    InstanceIdentityStoreView, set_instance_identity_store,
};
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimiter};
use sb_sqlite::Db;
use sb_web::daemon::daemon_cli::DaemonContext;
use sb_web::dashboard::server::{
    ConsolidationServices, DaemonWiring, DashboardServer, DashboardServerOptions, ExtendedServices,
};
use sb_web::dashboard::server_types::Machine;
use sb_web::dashboard::test_hooks::set_clock;
use w10_web3_held_out_support::daemon::Silent;
use w10_web3_held_out_support::dashboard::Told;
use w10_web3_held_out_support::*;

/// The recorder's identity stores; what they are asked is noted.
struct Identities {
    table: Rc<Table>,
    ids: &'static [&'static str],
    owner: Option<&'static str>,
    fails: &'static [&'static str],
}

fn identities(kind: &str, table: Rc<Table>) -> Identities {
    const BOTH: &[&str] = &["p-owner", "p-guest"];
    const ALL: &[&str] = &["verify", "ownerProfileId", "has", "count"];
    let (ids, owner, fails): (&[&str], _, &[&str]) = match kind {
        "shared" => (BOTH, Some("p-owner"), &[]),
        "sole" => (&["p-owner"], Some("p-owner"), &[]),
        "ownerless" => (BOTH, None, &[]),
        "guests" => (&["p-guest"], None, &[]),
        "broken" => (&[], None, ALL),
        "half" => (BOTH, Some("p-owner"), &["count"]),
        _ => (&[], None, &[]),
    };
    Identities {
        table,
        ids,
        owner,
        fails,
    }
}

impl Identities {
    fn asked<T>(&self, name: &str, given: &[&str], value: T) -> Result<T, AppError> {
        let given = given.iter().map(|text| Value::from(*text)).collect();
        self.table.note(&format!("identity.{name}"), given);
        if self.fails.contains(&name) {
            let mut error = AppError::new("identities are locked");
            error.name = "Error".to_owned();
            return Err(error);
        }
        Ok(value)
    }
}

impl InstanceIdentityStoreView for Identities {
    fn verify(&self, id: &str, token: &str) -> Result<bool, AppError> {
        let known = self.ids.contains(&id) && token == format!("t-{id}");
        self.asked("verify", &[id, token], known)
    }
    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        self.asked("ownerProfileId", &[], self.owner.map(str::to_owned))
    }
    fn has(&self, id: &str) -> Result<bool, AppError> {
        self.asked("has", &[id], self.ids.contains(&id))
    }
    fn count(&self) -> Result<f64, AppError> {
        self.asked("count", &[], self.ids.len() as f64)
    }
}

/// Runs `work` on a thread of its own while this one serves.
async fn aside<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let thread = std::thread::spawn(work);
    while !thread.is_finished() {
        sb_rt::sleep(1.0).await;
    }
    thread.join().unwrap()
}

const CONTINUE: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";

/// Writes each part on its own, then reads: to the end, or until the server says to go on.
fn talk(mut socket: &TcpStream, parts: &[Vec<u8>], held: bool) -> Vec<u8> {
    // Only a server that never answers meets it.
    let wait = Some(Duration::from_secs(120));
    socket.set_read_timeout(wait).unwrap();
    socket.set_nodelay(true).unwrap();
    for part in parts {
        // A server that refuses a body may close before it is all written.
        if socket.write_all(part).is_err() {
            break;
        }
    }
    let mut got = Vec::new();
    let mut chunk = [0_u8; 65_536];
    while !(held && got == CONTINUE) {
        match socket.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => got.extend_from_slice(&chunk[..read]),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => break,
            Err(e) => panic!("no answer: {e}"),
        }
    }
    got
}

fn find(bytes: &[u8], what: &[u8]) -> Option<usize> {
    bytes.windows(what.len()).position(|w| w == what)
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.split("\r\n").skip(1).find_map(|line| {
        let (n, value) = line.split_once(": ")?;
        n.eq_ignore_ascii_case(name).then_some(value)
    })
}

/// Each answer as (head, body); a chunked body is joined.
fn answers_of(mut raw: &[u8]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    while !raw.is_empty() {
        let split = find(raw, b"\r\n\r\n").unwrap_or(raw.len());
        let head: String = raw[..split].iter().map(|b| char::from(*b)).collect();
        raw = raw.get(split + 4..).unwrap_or_default();
        let mut body = Vec::new();
        if raw.starts_with(b"HTTP/") {
            // An answer without a body, whatever its head announces.
        } else if header(&head, "transfer-encoding") == Some("chunked") && !raw.is_empty() {
            loop {
                let end = find(raw, b"\r\n").unwrap();
                let size = std::str::from_utf8(&raw[..end]).unwrap();
                let size = usize::from_str_radix(size, 16).unwrap();
                body.extend_from_slice(&raw[end + 2..end + 2 + size]);
                raw = &raw[end + 4 + size..];
                if size == 0 {
                    break;
                }
            }
        } else {
            let size = header(&head, "content-length").and_then(|n| n.parse().ok());
            let size = raw.len().min(size.unwrap_or(usize::MAX));
            body.extend_from_slice(&raw[..size]);
            raw = &raw[size..];
        }
        let lines = head.split("\r\n").map(|line| {
            if line.starts_with("Date: ") {
                "Date: <date>"
            } else {
                line
            }
        });
        let head = lines.collect::<Vec<_>>().join("\r\n");
        out.push((head, String::from_utf8_lossy(&body).into_owned()));
    }
    out
}

/// `text` with what is between `start` and the first character `ends` replaced, each time.
fn cut(text: &str, start: &str, with: &str, ends: impl Fn(char) -> bool) -> String {
    let mut parts = text.split(start);
    let mut out = parts.next().unwrap().to_owned();
    for part in parts {
        let end = part.find(&ends).unwrap_or(part.len());
        out.push_str(start);
        out.push_str(with);
        out.push_str(&part[end..]);
    }
    out
}

/// One recorded server and what its steps look at.
struct Running {
    server: DashboardServer,
    table: Rc<Table>,
    db: Db,
    database: String,
    credential: Option<String>,
    root: String,
    logger: &'static Logger,
    seen: usize,
    port: u16,
    /// This run's operator token.
    operator: Option<String>,
    /// The jobs and the token of an earlier run, in the order they came up.
    known: Vec<(String, String)>,
    held: Vec<(String, TcpStream, Vec<u8>)>,
    stopped: Option<sb_rt::Task<()>>,
}

impl Running {
    fn learn(&mut self, name: &str, value: String) {
        match self.known.iter_mut().find(|(n, _)| n == name) {
            Some((_, held)) => *held = value,
            None => self.known.push((name.to_owned(), value)),
        }
    }

    fn known(&self, name: &str) -> Option<&str> {
        let mut known = self.known.iter();
        known.find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    fn fill(&self, text: &str) -> Vec<u8> {
        let mut text = text.replace("{PORT}", &self.port.to_string());
        if let Some(operator) = &self.operator {
            text = text.replace("{OPERATOR}", operator);
        }
        for (name, value) in &self.known {
            text = text.replace(&format!("{{{name}}}"), value);
        }
        text.chars().map(|c| u8::try_from(c).unwrap()).collect()
    }

    fn mask(&self, text: &str) -> String {
        let mut text = text.to_owned();
        let operator = self.operator.clone().map(|t| ("OPERATOR".to_owned(), t));
        for (name, value) in self.known.iter().cloned().chain(operator) {
            if value.len() > 30 {
                text = text.replace(&value, &format!("<{name}>"));
            }
        }
        let here = format!("127.0.0.1:{}", self.port);
        // Windows' separator is escaped inside JSON.
        let escaped = self.root.replace('\\', "\\\\");
        let text = text
            .replace(&escaped, "<root>")
            .replace(&self.root, "<root>")
            .replace(&here, "127.0.0.1:<port>");
        let text = cut(&text, "operator.json.", "<tmp>", |c| c == '\'');
        let text = cut(&text, "\"remainingMs\":", "<n>", |c| !c.is_ascii_digit());
        let mut text = text;
        for decision in ["approved", "denied"] {
            // The databases below the dashboard keep the machine's time.
            let kept = format!("\"decision\":\"{decision}\",\"timestamp\":");
            text = cut(&text, &kept, "<n>", |c| !c.is_ascii_digit());
        }
        if !text.contains("\"channel\":\"dashboard\",\"uptime\"") {
            return text;
        }
        let text = cut(&text, "\"timestamp\":", "<time>", |c| c == ',');
        cut(&text, "\"uptime\":", "<n>", |c| c == ',')
    }

    fn lines(&mut self) -> Vec<String> {
        let ring = self.logger.ring_buffer();
        let fresh = &ring[self.seen..];
        self.seen = ring.len();
        let lines = fresh.iter().map(|entry| {
            let meta = entry.meta.clone().map(Value::Object);
            let meta = meta.map(|m| format!(" {}", json::stringify(&m).unwrap()));
            let message = entry.message.to_string_lossy();
            let line = format!(
                "{} {message}{}",
                entry.level.name(),
                meta.unwrap_or_default()
            );
            self.mask(&line)
        });
        lines.collect()
    }

    /// The credential file as the recorder describes it.
    fn file(&self) -> String {
        let path = self.credential.as_deref();
        let Some((path, about)) = path.and_then(|p| Some((p, std::fs::metadata(p).ok()?))) else {
            return "no file".to_owned();
        };
        if about.is_dir() {
            return "a directory".to_owned();
        }
        let mode = sb_log::node_fs::mode_of(&about) & 0o777;
        let text = std::fs::read_to_string(path).unwrap();
        let pid = format!("\"pid\":{},\"token\":\"", std::process::id());
        let shown = match text.split_once(&pid) {
            Some((start, rest)) => {
                let (token, end) = rest.split_at(43);
                let url_safe = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
                assert!(token.bytes().all(url_safe), "{token}");
                format!("{start}\"pid\":<pid>,\"token\":\"<token>{end}")
            }
            None => text,
        };
        self.mask(&format!("{mode:o} {shown}"))
    }

    async fn start(&mut self) {
        self.server.start().await.unwrap();
        self.port = self.server.port();
        if let Some(old) = self.operator.take() {
            self.learn("OLD", old);
        }
        let written = self.credential.as_ref().and_then(|file| {
            let text = std::fs::read_to_string(file).ok()?;
            self::text(&json::parse(&text).ok()?, "token")
        });
        self.operator = written;
    }

    /// `[[head, body], …]` of what came on a connection.
    fn answers(&mut self, raw: &[u8]) -> Value {
        let answers = answers_of(raw);
        let mut bodies = answers.iter().map(|(_, body)| body);
        let job = bodies.find_map(|body| {
            let (_, rest) = body.split_once("\"jobId\":\"")?;
            Some(rest[..36].to_owned())
        });
        match job {
            Some(job) => self.learn("JOB", job),
            None if self.known("JOB").is_none() => self.learn("JOB", "none".to_owned()),
            None => {}
        }
        let pairs = answers
            .iter()
            .map(|(head, body)| Value::Array(vec![self.mask(head).into(), self.mask(body).into()]));
        Value::Array(pairs.collect())
    }

    /// What a step gets, or `Undefined`.
    async fn take(&mut self, step: &Value) -> Value {
        self.table.update(get(step, "table"));
        if let Some(limits) = get(step, "limits") {
            self.server.set_rate_limiter(rate_limiter(limits));
        }
        if let Some(name) = text(step, "keep") {
            let job = self.known("JOB").unwrap().to_owned();
            self.learn(&name, job);
        }
        if let Some(statement) = text(step, "sql") {
            return sql(&self.db, &self.database, statement, flag(step, "write"));
        }
        if flag(step, "credential") {
            return self.file().into();
        }
        if flag(step, "clash") {
            let other = format!("{}/other.json", self.root);
            let second = Shape {
                port: self.port,
                token: Some("x".to_owned()),
                credential: Some(other.clone()),
                ..Shape::default()
            };
            let second = second.build(&self.db);
            let started = second.start().await;
            let said = started.map_or_else(|e| self.mask(&e.to_string()), |()| "started".into());
            second.stop().await;
            let left = std::path::Path::new(&other).exists();
            return Value::Array(vec![said.into(), Value::Bool(left)]);
        }
        if flag(step, "stopping") {
            let server = self.server.clone();
            self.stopped = Some(sb_rt::start(async move { server.stop().await }));
            let file = self.credential.clone().unwrap();
            let port = self.port;
            // Only a server that never closes meets it.
            let begun = std::time::Instant::now();
            while std::path::Path::new(&file).exists()
                || aside(move || TcpStream::connect(("127.0.0.1", port)).is_ok()).await
            {
                assert!(begun.elapsed().as_secs() < 120, "the server does not stop");
                sb_rt::sleep(5.0).await;
            }
        }
        if flag(step, "stopped") {
            self.stopped.take().unwrap().await;
        }
        if flag(step, "restart") {
            self.server.stop().await;
            self.start().await;
        }
        let port = self.port;
        let connect = move || TcpStream::connect(("127.0.0.1", port)).unwrap();
        let wire = list(step, "wire").iter();
        let parts = wire.map(|part| self.fill(&part.as_str().unwrap().to_string_lossy()));
        let parts: Vec<Vec<u8>> = parts.collect();
        if let Some(name) = text(step, "hold") {
            let held = aside(move || {
                let socket = connect();
                let got = talk(&socket, &parts, true);
                assert_eq!(got, CONTINUE, "held");
                socket
            });
            let rest = self.fill(&text(step, "rest").unwrap());
            let held = (name, held.await, rest);
            self.held.push(held);
            return Value::Undefined;
        }
        let raw = if let Some(name) = text(step, "finish") {
            let at = self.held.iter().position(|(n, ..)| *n == name).unwrap();
            let (_, socket, rest) = self.held.remove(at);
            aside(move || talk(&socket, &[rest], false)).await
        } else if flag(step, "leave") {
            aside(move || {
                let mut socket = connect();
                for part in parts {
                    socket.write_all(&part).unwrap();
                }
                // macOS refuses it for a peer that is gone.
                let _ = socket.shutdown(Shutdown::Both);
            })
            .await;
            return Value::Undefined;
        } else if !parts.is_empty() {
            aside(move || talk(&connect(), &parts, false)).await
        } else {
            return Value::Undefined;
        };
        self.answers(&raw)
    }
}

fn rate_limiter(limits: &Value) -> Rc<RateLimiter> {
    let options = RateLimitOptions {
        messages_per_minute: number(limits, "messagesPerMinute"),
        messages_per_hour: number(limits, "messagesPerHour"),
        tokens_per_day: number(limits, "tokensPerDay"),
        ..RateLimitOptions::default()
    };
    Rc::new(RateLimiter::new(options, None).unwrap())
}

/// The rows of a statement on the database at `path`; `Undefined` for one that writes.
fn sql(db: &Db, path: &str, statement: String, writes: bool) -> Value {
    let handle = db.open(path).unwrap();
    let rows = if writes {
        let run = db.with(&handle, move |c| sb_sqlite::exec(c, &statement));
        run.unwrap();
        Value::Undefined
    } else {
        let rows = db.with(&handle, move |c| sb_sqlite::all(c, &statement, &[]));
        Value::Array(rows.unwrap().into_iter().map(Value::Object).collect())
    };
    db.close(&handle).unwrap();
    rows
}

/// What a server is made with.
#[derive(Default)]
struct Shape {
    port: u16,
    ports: Vec<f64>,
    hosts: Vec<String>,
    token: Option<String>,
    credential: Option<String>,
    /// The home folder the server's skills live under, as the recorder gives the original one.
    home: String,
}

impl Shape {
    fn build(self, db: &Db) -> DashboardServer {
        DashboardServer::new(DashboardServerOptions {
            port: self.port,
            metrics: Rc::new(MetricsCollector::new()),
            get_memory_stats: Rc::new(|| Ok(None)),
            trusted_browser_ports: self.ports,
            bind_host: Some("127.0.0.1".to_owned()),
            allowed_hosts: Some(self.hosts),
            operator_credential_file: self.credential,
            dashboard_token: self.token,
            env: Rc::new(sb_log::runtime_paths::Env::default()),
            machine: Machine {
                world: World {
                    env: ProcessEnv::from_entries(vec![("HOME".to_owned(), self.home)]),
                    host: Rc::new(w10_web3_server_support::NoHost),
                    db: db.clone(),
                },
                registry_fetch: Rc::new(w10_web3_server_support::NoFetch),
            },
        })
        .unwrap()
    }
}

/// The credential's path, with what the setup puts there first.
fn credential(kind: Option<&str>, dir: &str) -> Option<String> {
    let path = sb_js::path::join(&[dir, "state/locks/operator.json"]);
    match kind {
        Some("none") => return None,
        Some("directory") => std::fs::create_dir_all(format!("{path}/kept")).unwrap(),
        Some("stale") => {
            std::fs::create_dir_all(format!("{dir}/state/locks")).unwrap();
            std::fs::write(&path, "of another run").unwrap();
            sb_log::node_fs::set_mode(&path, 0o644).unwrap();
        }
        Some("below a file") => std::fs::write(format!("{dir}/state"), "a file").unwrap(),
        _ => {}
    }
    Some(path)
}

fn build(setup: &Value, root: &TempDir, index: usize, logger: &'static Logger) -> Running {
    let dir = sb_js::path::join(&[&root.path(), &index.to_string()]);
    std::fs::create_dir_all(&dir).unwrap();
    let credential = credential(text(setup, "credential").as_deref(), &dir);
    let names = |member: &str| -> Vec<String> {
        let texts = list(setup, member).iter().filter_map(Value::as_str);
        texts.map(|t| t.to_string_lossy()).collect()
    };
    let services = names("services");
    let has = |service: &str| services.iter().any(|s| s == service);
    let breakers = list(setup, "breakers").iter().map(|row| {
        let row = row.as_array().unwrap();
        let breaker = CircuitBreaker::new(2.0, 1000.0, 3000.0);
        for _ in 0..row[1].as_number().unwrap() as usize {
            breaker.record_failure();
        }
        (row[0].as_str().unwrap().to_string_lossy(), Rc::new(breaker))
    });
    let table = Rc::new(Table {
        breakers: breakers.collect(),
        ..Table::default()
    });
    table.update(get(setup, "table"));
    let kind = text(setup, "identity").unwrap();
    set_instance_identity_store(Some(Rc::new(identities(&kind, table.clone()))));
    let told = Rc::new(Told(table.clone()));

    let db = Db::spawn().unwrap();
    let database = format!("{dir}/daemon.db");
    let storage = Rc::new(DaemonStorage::new(db.clone(), database.clone()));
    storage.initialize().unwrap();
    let profiles = flag(setup, "users").then(|| {
        let handle = db.open(&database).unwrap();
        Rc::new(UserProfileStore::new(db.clone(), handle).unwrap())
    });
    for statement in names("database") {
        sql(&db, &database, statement, true);
    }

    let server = Shape {
        port: 0,
        ports: list(setup, "ports")
            .iter()
            .filter_map(Value::as_number)
            .collect(),
        hosts: names("hosts"),
        token: text(setup, "token"),
        credential: credential.clone(),
        home: root.join("user"),
    }
    .build(&db);
    let config = get(setup, "config").and_then(Value::as_object).cloned();
    server.register_extended_services(ExtendedServices {
        soul_loader: has("souls").then(|| told.clone() as _),
        user_profile_store: profiles.map(|p| p as _),
        config_snapshot: config.map(|c| Rc::new(move || c.clone()) as _),
        ..ExtendedServices::default()
    });
    server.register_consolidation_deployment_services(ConsolidationServices {
        readiness_checker: has("readiness").then(|| told.clone() as _),
        ..ConsolidationServices::default()
    });
    if let Some(limits) = get(setup, "limits") {
        server.set_rate_limiter(rate_limiter(limits));
    }
    let ledger = Rc::new(Ledger {
        table: table.clone(),
        rows: RefCell::default(),
    });
    if has("budget") {
        server.set_unified_budget_manager(Rc::new(UnifiedBudgetManager::new(
            ledger.clone(),
            Rc::new(Silent),
            Some(Rc::new(|_| None)),
            BudgetProcessOptions::default(),
        )));
    }
    let queue = Rc::new(ApprovalQueue::new(storage.clone(), 30.0, None));
    let config = w10_web3_server_support::daemon::config();
    let cli_context = Rc::new(DaemonContext {
        heartbeat_loop: told.clone(),
        registry: Rc::new(TriggerRegistry::new()),
        budget_tracker: Rc::new(BudgetTracker::new(ledger, config.budget.clone())),
        approval_queue: queue.clone(),
        storage: storage.clone(),
        config: Rc::new(config),
        digest_reporter: has("digest").then(|| told.clone() as _),
        notification_router: has("notifications").then(|| told.clone() as _),
        memory_manager: None,
        learning_storage: None,
        chain_resilience_config: None,
        agent_manager: has("control").then(|| told.clone() as _),
        agent_budget_tracker: None,
        delegation_manager: None,
        delegation_log: None,
        tier_router: Some(Rc::new(TierRouter::new(&[], None).unwrap())),
        consolidation_engine: has("engine").then(|| told.clone() as _),
        deployment_executor: None,
        readiness_checker: None,
        deploy_trigger: None,
    });
    server.set_daemon_context(DaemonWiring {
        approval_queue: Some(queue),
        daemon_storage: Some(storage),
        cli_context: Some(cli_context),
        ..DaemonWiring::default()
    });
    Running {
        server,
        table,
        db,
        database,
        credential,
        root: root.path(),
        seen: logger.ring_buffer().len(),
        logger,
        port: 0,
        operator: None,
        known: Vec::new(),
        held: Vec::new(),
        stopped: None,
    }
}

fn shown(value: &Value) -> String {
    match value {
        Value::Undefined => "nothing".to_owned(),
        value => json::stringify(value).unwrap(),
    }
}

/// What the recorder kept of a step: what it got, the calls and the log lines.
fn recorded_of(step: &Value, texts: &[Value]) -> [String; 3] {
    let mut got = get(step, "got").cloned().unwrap_or(Value::Undefined);
    if get(step, "wire").is_some() || get(step, "finish").is_some() {
        let answers = got.as_array().unwrap_or_default().iter().map(|pair| {
            let pair = pair.as_array().unwrap().iter();
            let pair = pair.map(|at| texts[at.as_number().unwrap() as usize].clone());
            Value::Array(pair.collect())
        });
        if got != Value::Undefined {
            got = Value::Array(answers.collect());
        }
    }
    let lines = |name: &str| {
        let lines = list(step, name).iter();
        let lines: Vec<String> = lines
            .map(|l| l.as_str().unwrap().to_string_lossy())
            .collect();
        format!("{lines:?}")
    };
    [shown(&got), lines("calls"), lines("logs")]
}

#[test]
fn the_server_answers_logs_and_keeps_its_credential_as_the_original_does() {
    replay(false);
}

/// The servers whose recording holds the system's own error texts (`EADDRINUSE`, `EISDIR`,
/// `ENOTDIR`).
#[test]
fn the_credential_file_servers_answer_as_recorded_with_the_systems_error_texts() {
    replay(true);
}

/// Replays the servers named `credential …`, or all the others.
fn replay(credential: bool) {
    // The process has one logger.
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let unhandled = Rc::new(RefCell::new(None::<Rc<Table>>));
    let heard = unhandled.clone();
    let hooks = sb_rt::Hooks {
        rejection: Box::new(move |_, thrown| {
            let table = heard.borrow();
            let line = format!("unhandled {}", thrown.0);
            table.as_ref().unwrap().calls.borrow_mut().push(line);
        }),
        ..sb_rt::Hooks::default()
    };
    sb_rt::run_with(hooks, async move {
        let root = TempDir::new("sb-webt3-");
        let logger = sb_log::logger::create_logger_with_console(
            "debug",
            &root.join("replay.log"),
            Box::new(std::io::sink()),
        )
        .unwrap();
        // Windows' own recording, where there is one: paths and modes are the system's.
        let windows = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/sb-web/W10-WEBT3/held-out.windows.json"
        ));
        let fixture = if cfg!(windows) && sb_replay::exists(windows) {
            sb_replay::read_to_string(windows).unwrap()
        } else {
            sb_replay::fixture_str!("sb-web/W10-WEBT3/held-out.json").to_owned()
        };
        let fixture = json::parse(&fixture).unwrap();
        let mut clock = number(&fixture, "clock").unwrap();
        let mut wrong = Vec::new();
        let mut ran = 0;
        for (index, recorded) in list(&fixture, "servers").iter().enumerate() {
            let name = text(recorded, "name").unwrap();
            if name.starts_with("credential ") != credential {
                // The clock runs on through the servers left to the other test.
                for step in list(recorded, "steps") {
                    clock += number(step, "advance").unwrap_or(0.0);
                }
                continue;
            }
            ran += 1;
            let setup = get(recorded, "setup").unwrap();
            let texts = list(recorded, "texts");
            set_clock(Some(clock));
            let mut running = build(setup, &root, index, logger);
            let table = running.table.clone();
            *unhandled.borrow_mut() = Some(table.clone());
            for step in list(recorded, "steps") {
                table.calls.borrow_mut().clear();
                clock += number(step, "advance").unwrap_or(0.0);
                set_clock(Some(clock));
                let got = if flag(step, "start") {
                    running.start().await;
                    Value::Undefined
                } else if flag(step, "stop") {
                    let file = running.credential.clone();
                    match text(setup, "tamper").as_deref() {
                        None => {}
                        Some("removed") => std::fs::remove_file(file.unwrap()).unwrap(),
                        Some(more) => {
                            let more = if more == "same" { "" } else { more };
                            let file = file.unwrap();
                            let held = std::fs::read_to_string(&file).unwrap();
                            std::fs::write(&file, held + more).unwrap();
                        }
                    }
                    running.server.stop().await;
                    running.file().into()
                } else {
                    running.take(step).await
                };
                let want = recorded_of(step, texts);
                let calls = table.calls.borrow().clone();
                let calls: Vec<String> = calls.iter().map(|c| running.mask(c)).collect();
                let logs = running.lines();
                let got = [shown(&got), format!("{calls:?}"), format!("{logs:?}")];
                for (want, got) in want.iter().zip(&got).filter(|(w, g)| w != g) {
                    let what = json::stringify(step).unwrap();
                    let what: String = what.chars().take(260).collect();
                    wrong.push(format!("{name}: {what}\n  want {want}\n  got  {got}"));
                }
            }
            running.server.stop().await;
        }
        set_clock(None);
        assert_eq!(ran, if credential { 8 } else { 13 });
        let total = wrong.len();
        wrong.truncate(40);
        assert!(wrong.is_empty(), "{total} differ\n{}", wrong.join("\n"));
    })
    .unwrap();
}
