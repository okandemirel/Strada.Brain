//! The original dashboard server's recorded answers with services registered
//! (`fixtures/sb-web/W10-WEB3/record-held-out.ts`), asked of this one, and the calls each
//! request makes of them.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
mod w10_web3_held_out_support;
mod w10_web3_server_support;

use std::cell::RefCell;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::rc::Rc;
use std::time::Duration;

use common::TempDir;
use sb_budget::budget::unified_budget_manager::{BudgetProcessOptions, UnifiedBudgetManager};
use sb_budget::daemon::budget::budget_tracker::BudgetTracker;
use sb_contracts::config::subsystem_config_types::ChainResilienceConfig;
use sb_contracts::daemon::daemon_types::{ITrigger, TriggerState, TriggerType};
use sb_daemon::daemon::resilience::circuit_breaker::CircuitBreaker;
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::webhook_trigger::WebhookTrigger;
use sb_extensions::env::ProcessEnv;
use sb_extensions::skills::World;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::json::{self, Value};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_security::channels::web::instance_authorization::{
    InstanceIdentityStoreView, set_instance_identity_store,
};
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimiter};
use sb_sqlite::Db;
use sb_web::daemon::daemon_cli::DaemonContext;
use sb_web::dashboard::server::{
    AgentServices, ConsolidationServices, CoreServices, DaemonWiring, DashboardServer,
    DashboardServerOptions, ExtendedServices,
};
use sb_web::dashboard::server_types::Machine;
use sb_web::dashboard::test_hooks::set_clock;
use w10_web3_held_out_support::daemon::{Scheduled, Silent};
use w10_web3_held_out_support::dashboard::Told;
use w10_web3_held_out_support::*;
use w10_web3_server_support::memory::Memory;

/// The owner and a guest, or nobody.
struct Identities(bool);

impl InstanceIdentityStoreView for Identities {
    fn verify(&self, id: &str, token: &str) -> Result<bool, sb_contracts::AppError> {
        Ok(self.has(id)? && token == format!("t-{id}"))
    }
    fn owner_profile_id(&self) -> Result<Option<String>, sb_contracts::AppError> {
        Ok(self.0.then(|| "p-owner".to_owned()))
    }
    fn has(&self, id: &str) -> Result<bool, sb_contracts::AppError> {
        Ok(self.0 && matches!(id, "p-owner" | "p-guest"))
    }
    fn count(&self) -> Result<f64, sb_contracts::AppError> {
        Ok(if self.0 { 2.0 } else { 0.0 })
    }
}

/// The request's answer off a socket of its own, read on another thread.
async fn exchange(port: u16, wire: Vec<u8>, silent: bool) -> Vec<u8> {
    let client = std::thread::spawn(move || {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let wait = Duration::from_millis(if silent { 250 } else { 60_000 });
        socket.set_read_timeout(Some(wait)).unwrap();
        // A server that refuses a body may close before it is all written.
        let _ = socket.write_all(&wire);
        let mut answer = Vec::new();
        let _ = socket.read_to_end(&mut answer);
        answer
    });
    while !client.is_finished() {
        sb_rt::sleep(1.0).await;
    }
    client.join().unwrap()
}

fn find(bytes: &[u8], what: &[u8]) -> Option<usize> {
    bytes.windows(what.len()).position(|w| w == what)
}

fn dechunk(mut body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(end) = find(body, b"\r\n") {
        let size = std::str::from_utf8(&body[..end]).unwrap();
        let size = usize::from_str_radix(size, 16).unwrap();
        if size == 0 {
            break;
        }
        out.extend_from_slice(&body[end + 2..end + 2 + size]);
        body = &body[end + 4 + size..];
    }
    out
}

/// What the recorder masks: numbers of this run, the time of a health answer and the directory.
fn masked(mut body: String, root: &str) -> String {
    let keys = [
        ("uptime", 1),
        ("startTime", 1),
        ("cumulativeUptimeMs", 1),
        ("firstBootTs", 1),
        ("timestamp", 12),
    ];
    for (key, least) in keys {
        let key = format!("\"{key}\":");
        let mut from = 0;
        while let Some(found) = body[from..].find(&key) {
            from += found + key.len();
            let length = body[from..]
                .find(|c: char| !(c.is_ascii_digit() || ".e+-".contains(c)))
                .unwrap();
            if length >= least {
                body.replace_range(from..from + length, "<n>");
            }
        }
    }
    let time = "\"timestamp\":\"";
    if body.starts_with("{\"status\":")
        && let Some(found) = body.rfind(time)
    {
        let start = found + time.len() - 1;
        let end = start + 1 + body[start + 1..].find('"').unwrap();
        body.replace_range(start..=end, "<time>");
    }
    // As JSON writes a Windows path, then as it is.
    body.replace(&root.replace('\\', "\\\\"), "<root>")
        .replace(root, "<root>")
}

/// `[status, content type, body]`, or null when nothing was answered.
fn parse(raw: &[u8], root: &str) -> Value {
    let Some(split) = find(raw, b"\r\n\r\n") else {
        return Value::Null;
    };
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let header = |name: &str| {
        head.split("\r\n").skip(1).find_map(|line| {
            let (n, value) = line.split_once(':')?;
            n.eq_ignore_ascii_case(name)
                .then(|| value.trim().to_owned())
        })
    };
    let status: f64 = head.split(' ').nth(1).unwrap().parse().unwrap();
    let body = &raw[split + 4..];
    let body = match header("transfer-encoding") {
        Some(coding) if coding == "chunked" => dechunk(body),
        _ => body.to_vec(),
    };
    let body = masked(String::from_utf8_lossy(&body).into_owned(), root);
    let r#type = header("content-type").map_or(Value::Null, Value::from);
    Value::Array(vec![status.into(), r#type, body.into()])
}

/// One recorded server and what of it the steps look at.
struct Built {
    server: DashboardServer,
    table: Rc<Table>,
    db: Db,
    dir: String,
    hooks: Vec<(String, Rc<WebhookTrigger>)>,
    tiers: Rc<TierRouter>,
}

fn rate_limiter(limits: &Value) -> Rc<RateLimiter> {
    let options = RateLimitOptions {
        messages_per_minute: number(limits, "messagesPerMinute"),
        daily_budget_usd: number(limits, "dailyBudgetUsd"),
        ..RateLimitOptions::default()
    };
    Rc::new(RateLimiter::new(options, None).unwrap())
}

fn resilience(config: &Value) -> ChainResilienceConfig {
    ChainResilienceConfig {
        rollback_enabled: flag(config, "rollbackEnabled"),
        parallel_enabled: flag(config, "parallelEnabled"),
        max_parallel_branches: number(config, "maxParallelBranches").unwrap(),
        compensation_timeout_ms: number(config, "compensationTimeoutMs").unwrap(),
    }
}

fn metrics_of(setup: &Value) -> Rc<MetricsCollector> {
    let metrics = MetricsCollector::new();
    for call in list(setup, "toolCalls") {
        let call = call.as_array().unwrap();
        let name = call[0].as_str().unwrap().to_string_lossy();
        let error = call.get(3).and_then(Value::as_str);
        let took = call[1].as_number().unwrap();
        let done = call[2] == Value::Bool(true);
        metrics.record_tool_call(&name, took, done, error).unwrap();
    }
    Rc::new(metrics)
}

/// A trigger registry holding the setup's.
fn scheduled(setup: &Value) -> Rc<TriggerRegistry> {
    let registry = TriggerRegistry::new();
    for row in list(setup, "triggers") {
        let row = row.as_array().unwrap();
        let of = |at: usize| row[at].as_str().unwrap().to_string_lossy();
        let trigger = Scheduled {
            name: of(0),
            r#type: TriggerType::parse(&of(1)).unwrap(),
            state: TriggerState::parse(&of(2)).unwrap(),
            next_run: row[3].as_number(),
        };
        registry.register(Rc::new(trigger)).unwrap();
    }
    Rc::new(registry)
}

fn sql(db: &Db, path: &str, statements: &[Value]) {
    let handle = db.open(path).unwrap();
    for statement in statements {
        let statement = statement.as_str().unwrap().to_string_lossy();
        let run = db.with(&handle, move |c| sb_sqlite::exec(c, &statement));
        run.unwrap();
    }
    db.close(&handle).unwrap();
}

fn build(setup: &Value, root: &TempDir, index: usize) -> Built {
    let dir = root.join(&index.to_string());
    std::fs::create_dir_all(&dir).unwrap();
    let services = list(setup, "services");
    let has = |service: &str| {
        let mut names = services.iter().filter_map(Value::as_str);
        names.any(|name| name.to_string_lossy() == service)
    };
    let db = Db::spawn().unwrap();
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
        channel: text(setup, "channelName").unwrap_or_default(),
        ..Table::default()
    });
    table.update(get(setup, "table"));
    let told = Rc::new(Told(table.clone()));

    let filled = |kind: &str, open: &dyn Fn(String)| {
        let statements = get(get(setup, "databases")?, kind)?.as_array()?;
        let path = format!("{dir}/{kind}.db");
        open(path.clone());
        sql(&db, &path, statements);
        Some(path)
    };
    let daemon = std::cell::OnceCell::new();
    filled("daemon", &|path| {
        let storage = DaemonStorage::new(db.clone(), path);
        storage.initialize().unwrap();
        let _ = daemon.set(Rc::new(storage));
    });
    let learning = std::cell::OnceCell::new();
    filled("learning", &|path| {
        let storage = LearningStorage::with_strada_home(db.clone(), path, root.join("home"));
        storage.initialize().unwrap();
        let _ = learning.set(Rc::new(storage));
    });
    let stored = std::cell::OnceCell::new();
    filled("metrics", &|path| {
        let storage = MetricsStorage::new(db.clone(), path);
        storage.initialize().unwrap();
        let _ = stored.set(Rc::new(storage));
    });
    let goals = std::cell::OnceCell::new();
    filled("goals", &|path| {
        let mut storage = GoalStorage::new(db.clone(), path);
        storage.initialize().unwrap();
        let _ = goals.set(Rc::new(storage));
    });

    let stats = get(setup, "memoryStats").cloned();
    let home = ("STRADA_HOME".to_owned(), root.join("home"));
    let server = DashboardServer::new(DashboardServerOptions {
        port: 0,
        metrics: metrics_of(setup),
        get_memory_stats: Rc::new(move || Ok(stats.clone())),
        trusted_browser_ports: Vec::new(),
        bind_host: Some("127.0.0.1".to_owned()),
        allowed_hosts: Some(Vec::new()),
        operator_credential_file: Some(format!("{dir}/operator.json")),
        dashboard_token: None,
        env: Rc::new(sb_log::runtime_paths::Env::default()),
        machine: Machine {
            world: World {
                env: ProcessEnv::from_entries(vec![home]),
                host: Rc::new(w10_web3_server_support::NoHost),
                db: db.clone(),
            },
            registry_fetch: Rc::new(w10_web3_server_support::NoFetch),
        },
    })
    .unwrap();

    server.register_services(CoreServices {
        memory_manager: has("memory").then(|| Rc::new(Memory((*told).clone())) as _),
        channel: has("channel").then(|| told.clone() as _),
        metrics_storage: stored.get().cloned(),
        learning_storage: learning.get().cloned(),
        goal_storage: goals.get().cloned(),
        chain_resilience_config: get(setup, "resilience").map(resilience),
        ..CoreServices::default()
    });
    server.register_agent_services(AgentServices {
        agent_manager: has("agents").then(|| told.clone() as _),
        agent_budget_tracker: has("usages").then(|| told.clone() as _),
    });
    if has("delegationLog") {
        server.register_delegation_services(told.clone(), told.clone());
    }
    server.register_consolidation_deployment_services(ConsolidationServices {
        consolidation_engine: has("consolidation").then(|| told.clone() as _),
        deployment_executor: has("deployment").then(|| told.clone() as _),
        readiness_checker: has("readiness").then(|| told.clone() as _),
    });
    let config = get(setup, "config").and_then(Value::as_object).cloned();
    server.register_extended_services(ExtendedServices {
        tool_registry: has("tools").then(|| told.clone() as _),
        orchestrator_sessions: has("sessions").then(|| told.clone() as _),
        soul_loader: has("souls").then(|| told.clone() as _),
        config_snapshot: config.map(|c| Rc::new(move || c.clone()) as _),
        provider_manager: has("providers").then(|| told.clone() as _),
        user_profile_store: has("users").then(|| told.clone() as _),
        embedding_status_provider: has("embedding").then(|| told.clone() as _),
        task_manager: has("tasks").then(|| told.clone() as _),
        ..ExtendedServices::default()
    });
    if has("router") {
        server.set_provider_router(told.clone());
    }
    if has("skills") {
        server.register_skill_manager(told.clone());
    }
    if let Some(limits) = get(setup, "limits") {
        server.set_rate_limiter(rate_limiter(limits));
    }
    let ledger = Rc::new(Ledger {
        table: table.clone(),
        rows: Default::default(),
    });
    if has("budget") {
        server.set_unified_budget_manager(Rc::new(UnifiedBudgetManager::new(
            ledger.clone(),
            Rc::new(Silent),
            Some(Rc::new(|_| None)),
            BudgetProcessOptions::default(),
        )));
    }

    let queue = has("queue").then(|| {
        let storage = daemon.get().unwrap().clone();
        Rc::new(ApprovalQueue::new(storage, 30.0, None))
    });
    let hooks = list(setup, "webhooks").iter().map(|name| {
        let name = name.as_str().unwrap().to_string_lossy();
        let hook = WebhookTrigger::new(&name, &"do it".into(), None);
        (name, Rc::new(hook))
    });
    let hooks: Vec<_> = hooks.collect();
    let hooked = get(setup, "webhooks").is_some();
    let tiers = Rc::new(TierRouter::new(&[], None).unwrap());
    let registry = scheduled(setup);
    let cli_context = has("cli").then(|| {
        let config = w10_web3_server_support::daemon::config();
        Rc::new(DaemonContext {
            heartbeat_loop: told.clone(),
            registry: registry.clone(),
            budget_tracker: Rc::new(BudgetTracker::new(ledger, config.budget.clone())),
            approval_queue: queue.clone().unwrap(),
            storage: daemon.get().unwrap().clone(),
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
            tier_router: has("tiers").then(|| tiers.clone()),
            consolidation_engine: has("engine").then(|| told.clone() as _),
            deployment_executor: None,
            readiness_checker: None,
            deploy_trigger: None,
        })
    });
    let notices = get(setup, "notices").map(|_| {
        let notices = list(setup, "notices").iter();
        let texts = notices.map(|n| n.as_str().unwrap().to_string_lossy());
        texts.collect()
    });
    server.set_daemon_context(DaemonWiring {
        heartbeat_loop: has("looping").then(|| told.clone() as _),
        registry: get(setup, "triggers").map(|_| registry),
        approval_queue: queue,
        webhook_triggers: hooked.then(|| hooks.clone()),
        webhook_secret: hooked.then(|| "the-hook-secret".to_owned()),
        capability_manifest: text(setup, "manifest"),
        startup_notices: notices,
        daemon_storage: daemon.get().cloned(),
        history_depth: number(setup, "historyDepth"),
        trigger_fire_retention_days: number(setup, "retentionDays"),
        auto_updater: has("updater").then(|| told.clone() as _),
        cli_context,
        ..DaemonWiring::default()
    });
    if let Some(files) = get(setup, "home").and_then(Value::as_object) {
        std::fs::create_dir_all(root.join("home")).unwrap();
        for (name, body) in files.iter() {
            let path = root.join(&format!("home/{}", name.to_string_lossy()));
            std::fs::write(path, body.as_str().unwrap().to_string_lossy()).unwrap();
        }
    }
    Built {
        server,
        table,
        db,
        dir,
        hooks,
        tiers,
    }
}

impl Built {
    /// What a step looks at, as the recorder writes it.
    fn read(&self, step: &Value, root: &TempDir) -> Value {
        if let Some(statement) = text(step, "sql") {
            let path = format!("{}/{}.db", self.dir, text(step, "db").unwrap());
            if flag(step, "write") {
                sql(&self.db, &path, &[statement.into()]);
                return Value::Undefined;
            }
            let handle = self.db.open(&path).unwrap();
            let rows = self
                .db
                .with(&handle, move |c| sb_sqlite::all(c, &statement, &[]));
            self.db.close(&handle).unwrap();
            let rows = rows.unwrap().into_iter().map(Value::Object);
            return Value::Array(rows.collect());
        }
        if let Some(name) = text(step, "hook") {
            let (_, hook) = self.hooks.iter().find(|(n, _)| *n == name).unwrap();
            let summary = hook.preview_fire_description(0.0).unwrap().unwrap();
            hook.on_fired(0.0).unwrap();
            return summary.into();
        }
        if let Some(name) = text(step, "file") {
            let file = std::fs::read_to_string(root.join(&format!("home/{name}")));
            return file.map_or(Value::Null, Value::from);
        }
        if let Some(task) = text(step, "tier") {
            let tier = self.tiers.get_override(&task);
            return tier.map_or(Value::Null, |t| t.as_str().into());
        }
        Value::Undefined
    }
}

/// The request's bytes. The head is latin1: a path may hold any byte.
fn wire(step: &Value, port: u16, job: &str) -> Vec<u8> {
    let method = text(step, "method").unwrap();
    let path = text(step, "path").unwrap().replace("{JOB}", job);
    let headers = list(step, "headers").iter().map(|pair| {
        let pair = pair.as_array().unwrap();
        let of = |at: usize| pair[at].as_str().unwrap().to_string_lossy();
        (of(0), of(1))
    });
    let headers: Vec<(String, String)> = headers.collect();
    let mut head = format!("{method} {path} HTTP/1.1\r\n");
    if !headers.iter().any(|(name, _)| name == "Host") {
        head.push_str(&format!("Host: 127.0.0.1:{port}\r\n"));
    }
    if method != "GET" {
        head.push_str(&format!("Origin: http://127.0.0.1:{port}\r\n"));
    }
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    let hex = text(step, "hex").map(|hex| {
        let pairs = (0..hex.len()).step_by(2);
        let bytes = pairs.map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap());
        bytes.collect()
    });
    let body = hex.or_else(|| text(step, "body").map(String::into_bytes));
    if let Some(body) = &body {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("Connection: close\r\n\r\n");
    let mut wire: Vec<u8> = head.chars().map(|c| u8::try_from(c).unwrap()).collect();
    wire.extend(body.unwrap_or_default());
    wire
}

fn job_id(answer: &Value) -> Option<String> {
    let body = answer.as_array()?.get(2)?.as_str()?.to_string_lossy();
    let (_, rest) = body.split_once("\"jobId\":\"")?;
    Some(rest.split_once('"')?.0.to_owned())
}

#[test]
fn the_server_answers_and_calls_its_services_as_the_original_does() {
    // What nobody catches, among the calls it follows.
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
        let _ = sb_log::logger::create_logger_with_console(
            "error",
            "/dev/null",
            Box::new(std::io::sink()),
        );
        // Windows' own recording, where there is one: paths and modes are the system's.
        let windows = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/sb-web/W10-WEB3/held-out.windows.json"
        ));
        let fixture = if cfg!(windows) && sb_replay::exists(windows) {
            sb_replay::read_to_string(windows).unwrap()
        } else {
            sb_replay::fixture_str!("sb-web/W10-WEB3/held-out.json").to_owned()
        };
        let fixture = json::parse(&fixture).unwrap();
        let root = TempDir::new("sb-web3-");
        let mut clock = number(&fixture, "clock").unwrap();
        let mut wrong = Vec::new();
        for (index, recorded) in list(&fixture, "servers").iter().enumerate() {
            set_clock(Some(clock));
            let name = text(recorded, "name").unwrap();
            let setup = get(recorded, "setup").unwrap();
            let shared = text(setup, "identity").as_deref() == Some("shared");
            set_instance_identity_store(Some(Rc::new(Identities(shared))));
            let built = build(setup, &root, index);
            *unhandled.borrow_mut() = Some(built.table.clone());
            built.server.start().await.unwrap();
            let port = built.server.port();
            let answers = list(recorded, "answers");
            let mut job = "{JOB}".to_owned();
            for step in list(recorded, "steps") {
                built.table.calls.borrow_mut().clear();
                clock += number(step, "advance").unwrap_or(0.0);
                set_clock(Some(clock));
                built.table.update(get(step, "table"));
                let (what, want, got) = if get(step, "path").is_some() {
                    let silent = flag(step, "silent");
                    let raw = exchange(port, wire(step, port, &job), silent).await;
                    let answer = parse(&raw, &root.path());
                    job = job_id(&answer).unwrap_or(job);
                    let show = |answer: &Value, calls: &[String]| {
                        let answer = json::stringify(answer).unwrap();
                        format!("{} {calls:?}", answer.replace(&job, "<job>"))
                    };
                    let calls = list(step, "calls").iter();
                    let calls = calls.map(|c| c.as_str().unwrap().to_string_lossy());
                    let calls: Vec<String> = calls.collect();
                    let recorded = &answers[number(step, "answer").unwrap() as usize];
                    let what = format!(
                        "{} {} {}",
                        text(step, "method").unwrap(),
                        text(step, "path").unwrap(),
                        json::stringify(get(step, "body").unwrap_or(&Value::Null)).unwrap()
                    );
                    // The last ones may follow the answer, and a silent step has none to wait for.
                    let mut waited = 0;
                    while built.table.calls.borrow().len() < calls.len() && waited < 60_000 {
                        sb_rt::sleep(1.0).await;
                        waited += 1;
                    }
                    let made = built.table.calls.borrow().clone();
                    (what, show(recorded, &calls), show(&answer, &made))
                } else {
                    let read = built.read(step, &root);
                    if read == Value::Undefined {
                        continue;
                    }
                    let read = json::stringify(&read).unwrap();
                    let what = json::stringify(step).unwrap();
                    (what, text(step, "read").unwrap(), read)
                };
                if want != got {
                    let what: String = what.chars().take(200).collect();
                    wrong.push(format!("{name}: {what}\n  want {want}\n  got  {got}"));
                }
            }
            built.server.stop().await;
        }
        set_clock(None);
        let total = wrong.len();
        wrong.truncate(40);
        assert!(wrong.is_empty(), "{total} differ\n{}", wrong.join("\n"));
    })
    .unwrap();
}
