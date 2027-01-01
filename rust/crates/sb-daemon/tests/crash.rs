//! The port and the original, each killed before and after every durable write of a heartbeat
//! tick and of an approval, and each then taking over what either left (`sb_replay::shadow`).
//! With no harness: the test binary is also the port's side. Needs `node` and the repository's
//! `node_modules`.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::rc::Rc;

use common::world::{Bus, Ledger, Tasks, Trace, set_clock};
use sb_budget::daemon::budget::budget_tracker::BudgetTracker;
use sb_contracts::config::subsystem_config_types::{
    DaemonBackoffConfig, DaemonBudgetConfig, DaemonConfig, DaemonHeartbeatConfig,
    DaemonSecurityConfig, DaemonTriggersConfig,
};
use sb_contracts::daemon::daemon_types::{
    BaseTriggerDef, ChecklistItem, ChecklistPriority, ChecklistTriggerDef, TriggerMetadata,
    TriggerType,
};
use sb_daemon::daemon::dedup::trigger_deduplicator::TriggerDeduplicator;
use sb_daemon::daemon::heartbeat_loop::{HeartbeatLoop, HeartbeatParts};
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::security::daemon_security_policy::DaemonSecurityPolicy;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::checklist_trigger::ChecklistTrigger;
use sb_daemon::daemon::triggers::cron_trigger::CronTrigger;
use sb_js::json::{self, Object, Value};
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_replay::object;
use sb_replay::shadow::{Bench, Crash, Input, Seed, Side};

/// Set in a process that is to be the port's side.
const ROLE: &str = "SB_CRASH_ROLE";
/// Set when the port's side is to name each write on its error output.
const LIST: &str = "SB_CRASH_LIST";
const START: f64 = 3_823_574_400_000.0;

struct Daemon {
    heartbeat: HeartbeatLoop,
    queue: Rc<ApprovalQueue>,
    policy: Rc<DaemonSecurityPolicy>,
    tasks: Rc<Tasks>,
}

fn daemon(path: &str) -> Daemon {
    let storage = Rc::new(DaemonStorage::new(sb_sqlite::Db::spawn().unwrap(), path));
    storage.initialize().unwrap();
    let trace = Rc::new(Trace::default());
    let tasks = Rc::new(Tasks::new(Rc::clone(&trace)));
    let config = DaemonConfig {
        heartbeat: DaemonHeartbeatConfig {
            interval_ms: 2_000_000_000.0,
            heartbeat_file: "HEARTBEAT.md".to_owned(),
            idle_pause: false,
        },
        security: DaemonSecurityConfig {
            approval_timeout_min: 10.0,
            auto_approve_tools: Vec::new(),
        },
        budget: DaemonBudgetConfig {
            daily_budget_usd: Some(10.0),
            warn_pct: 0.8,
            limit_scope: None,
        },
        backoff: DaemonBackoffConfig {
            base_cooldown_ms: 300_000.0,
            max_cooldown_ms: 3_600_000.0,
            failure_threshold: 2.0,
        },
        timezone: "UTC".to_owned(),
        triggers: DaemonTriggersConfig {
            webhook_secret: None,
            webhook_rate_limit: "10/min".to_owned(),
            dedup_window_ms: 0.0,
            default_debounce_ms: 500.0,
            checklist_morning_hour: 9.0,
            checklist_afternoon_hour: 14.0,
            checklist_evening_hour: 18.0,
        },
        trigger_fire_retention_days: 30.0,
    };
    let registry = Rc::new(TriggerRegistry::new());
    let minutely = TriggerMetadata {
        name: "minutely".to_owned(),
        description: "run minutely".into(),
        r#type: TriggerType::Cron,
        cooldown_seconds: None,
    };
    registry
        .register(Rc::new(
            CronTrigger::new(minutely, "* * * * *", Some("UTC")).unwrap(),
        ))
        .unwrap();
    let chores = ChecklistTriggerDef {
        base: BaseTriggerDef {
            name: "chores".to_owned(),
            action: "do the chores".into(),
            timeout: None,
            enabled: None,
            cooldown: None,
        },
        items: vec![ChecklistItem {
            text: "water".into(),
            checked: false,
            priority: ChecklistPriority::High,
            schedule: None,
            multiline_description: None,
        }],
    };
    registry
        .register(Rc::new(
            ChecklistTrigger::new(&chores, Some("UTC")).unwrap(),
        ))
        .unwrap();
    let bus = Rc::new(Bus(trace));
    let queue = Rc::new(ApprovalQueue::new(
        Rc::clone(&storage),
        config.security.approval_timeout_min,
        Some(bus.clone()),
    ));
    let policy = Rc::new(DaemonSecurityPolicy::new(
        Box::new(|_| Some(false)),
        Rc::clone(&queue),
        HashSet::new(),
        false,
    ));
    let heartbeat = HeartbeatLoop::new(HeartbeatParts {
        registry,
        task_manager: tasks.clone(),
        budget_tracker: Rc::new(BudgetTracker::new(
            Rc::new(Ledger(Rc::clone(&storage))),
            config.budget.clone(),
        )),
        security_policy: Rc::clone(&policy),
        approval_queue: Rc::clone(&queue),
        storage,
        identity_manager: None,
        event_bus: bus,
        config,
        deduplicator: Some(Rc::new(TriggerDeduplicator::new(0.0))),
        provider_health: ProviderHealthRegistry::new(
            PartialHealthConfig::default(),
            Env::default(),
        ),
    });
    Daemon {
        heartbeat,
        queue,
        policy,
        tasks,
    }
}

/// Raises the crash points; on request names each write first.
fn statement(phase: &str, sql: &str) {
    let verb = sql.split_whitespace().next().unwrap_or_default();
    if phase == "before"
        && matches!(verb, "INSERT" | "UPDATE" | "DELETE")
        && std::env::var_os(LIST).is_some()
    {
        let words: Vec<&str> = sql.split_whitespace().collect();
        eprintln!("sql {}", words.join(" "));
    }
    sb_replay::crash::sql_point(phase, sql);
}

/// What `fixtures/sb-daemon/W9-DMN1/driver.ts` does.
fn port_side() {
    sb_sqlite::on_statement(statement);
    sb_rt::run(async {
        sb_rt::use_virtual_time();
        set_clock(START);
        let mut made: Option<Daemon> = None;
        for line in std::io::stdin().lock().lines() {
            let request = json::parse(&line.unwrap()).unwrap();
            let words = request.as_array().unwrap();
            let op = words[0].as_str().unwrap().to_string_lossy();
            let text = |i: usize| words[i].as_str().unwrap().to_string_lossy();
            let mut reply = Value::Null;
            match op.as_str() {
                "init" => made = Some(daemon(&text(1))),
                "at" => set_clock(START + sb_replay::to_number(&words[1])),
                other => {
                    let daemon = made.as_ref().unwrap();
                    match other {
                        "start" => daemon.heartbeat.start().unwrap(),
                        "tick" => daemon.heartbeat.clone().tick().await.unwrap(),
                        "mode" => *daemon.tasks.submit_mode.borrow_mut() = text(1),
                        "settle" => daemon.tasks.settle(&text(1), "failed"),
                        "enqueue" => {
                            let mut params = Object::new();
                            params.insert("command", "make");
                            daemon
                                .policy
                                .request_approval(&text(1), &params, Some("nightly"))
                                .unwrap();
                        }
                        "approve" => {
                            let pending = daemon.queue.get_pending().unwrap();
                            reply = match pending.first() {
                                Some(first) => {
                                    let decided =
                                        daemon.queue.approve(&first.id, Some("operator")).unwrap();
                                    object([
                                        ("applied", decided.applied.into()),
                                        ("status", decided.status_text().into()),
                                    ])
                                }
                                None => "none".into(),
                            };
                        }
                        _ => panic!("an operation the port's side does not have: {other}"),
                    }
                }
            }
            println!("{}", json::stringify(&object([("ok", reply)])).unwrap());
        }
    })
    .unwrap();
}

/// A database with the random ids of its approvals blanked.
fn dump(file: &str) -> Result<Value, String> {
    let connection = sb_sqlite::open_database(file).map_err(|e| e.to_string())?;
    let dumped = sb_replay::schema::dump(|sql| {
        sb_sqlite::all(&connection, sql, &[])
            .map(|rows| rows.into_iter().map(Value::Object).collect())
    })
    .map_err(|e| e.to_string())?;
    Ok(mask(&without_digest_state(&dumped)))
}

/// `sb-records` leaves out `digest_state`, a table the original creates and nothing uses
/// (W4-REC1): its definitions are not compared.
fn without_digest_state(value: &Value) -> Value {
    let named = |v: &Value| {
        let entry = v.as_object();
        let name = entry.and_then(|o| o.get("name")).and_then(Value::as_str);
        name.is_some_and(|n| n.to_string_lossy().contains("digest_state"))
    };
    match value {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .filter(|v| !named(v))
                .map(without_digest_state)
                .collect(),
        ),
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(k, _)| *k != "digest_state")
                .map(|(k, v)| (k.clone(), without_digest_state(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn is_uuid(text: &str) -> bool {
    text.chars().count() == 36
        && text.chars().filter(|c| *c == '-').count() == 4
        && text.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// A dumped cell holds a value as SQL quotes it, and again as the hex of its bytes.
fn holds_uuid(text: &str) -> bool {
    let unquoted = text.trim_matches('\'');
    let unhexed: Option<String> = (text.chars().count() == 72).then(|| {
        let digits: Vec<u32> = text.chars().filter_map(|c| c.to_digit(16)).collect();
        digits
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|pair| char::from_u32(pair[0] * 16 + pair[1]))
            .collect()
    });
    is_uuid(unquoted) || unhexed.is_some_and(|u| is_uuid(&u))
}

fn mask(value: &Value) -> Value {
    match value {
        Value::String(s) if holds_uuid(&s.to_string_lossy()) => "<id>".into(),
        Value::Array(items) => Value::Array(items.iter().map(mask).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| match (k.to_string_lossy().as_str(), mask(v)) {
                    // The dump orders rows by their cells, so by the random id first.
                    ("rows", Value::Array(ref rows)) => {
                        let mut rows = rows.clone();
                        rows.sort_by_cached_key(|row| json::stringify(row).unwrap_or_default());
                        (k.clone(), Value::Array(rows))
                    }
                    (_, masked) => (k.clone(), masked),
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

fn both_sides_leave_and_recover_the_same_at_each_durable_write() {
    let bench = Bench::new().unwrap().with_databases(Box::new(dump));
    let init = format!(
        "[\"init\",\"{}/home/daemon.db\"]\n",
        bench.root().replace('\\', r"\\")
    );
    let told = |lines: &str| Input {
        stdin: format!("{init}{lines}").into_bytes(),
        files: vec![("home".to_owned(), Seed::Dir)],
        ..Input::default()
    };
    // Two approvals, one decided and one left to expire; a tick that fires both triggers, one
    // whose tasks fail at submission, and one that finds the second approval expired.
    let writes = told(concat!(
        "[\"start\"]\n",
        "[\"enqueue\",\"shell_exec\"]\n",
        "[\"enqueue\",\"git_push\"]\n",
        "[\"approve\"]\n",
        "[\"at\",60000]\n[\"tick\"]\n",
        "[\"settle\",\"task_1\"]\n[\"settle\",\"task_2\"]\n",
        "[\"mode\",\"failed\"]\n[\"at\",120000]\n[\"tick\"]\n",
        "[\"at\",900000]\n[\"tick\"]\n",
    ));
    let recovery = told(concat!(
        "[\"at\",1800000]\n[\"start\"]\n[\"tick\"]\n",
        "[\"at\",1860000]\n[\"tick\"]\n[\"approve\"]\n",
    ));
    let original = Side::original("rust/fixtures/sb-daemon/W9-DMN1/driver.ts");
    let port = Side::new(std::env::current_exe().unwrap()).env(ROLE, "driver");

    // The writes, in order.
    let listed = bench.run(&port.clone().env(LIST, "1"), &writes).unwrap();
    assert_eq!(
        listed.exit.code,
        Some(0),
        "{}",
        String::from_utf8_lossy(&listed.stderr)
    );
    let order: Vec<String> = String::from_utf8_lossy(&listed.stderr)
        .lines()
        .filter(|l| l.starts_with("sql "))
        .map(str::to_owned)
        .collect();
    assert!(order.len() > 20, "{order:?}");

    let mut seen: HashMap<&str, u32> = HashMap::new();
    for (at, write) in order.iter().enumerate() {
        let nth = seen.entry(write).or_default();
        *nth += 1;
        for phase in ["before", "after"] {
            let point = format!("{phase} {write}");
            // A statement that another one's text begins would be counted with it.
            let matrix = bench
                .matrix(
                    &original,
                    &port,
                    &writes,
                    &Crash::at(&point, *nth),
                    &recovery,
                )
                .unwrap();
            let what = format!("write {at}: {point} #{nth}");
            assert_eq!(matrix.crashed.exit.signal, Some(9), "{what}");
            assert_eq!(matrix.at_crash, [], "{what}");
            assert_eq!(matrix.recovered, [], "{what}");
        }
    }
    println!("{} durable writes:", order.len());
    for write in &order {
        println!("  {write}");
    }
}

/// The one thing of a harness `cargo test` needs: the names, and a filter.
fn main() {
    if std::env::var_os(ROLE).is_some() {
        port_side();
        return;
    }
    let name = "both_sides_leave_and_recover_the_same_at_each_durable_write";
    let args: Vec<String> = std::env::args().skip(1).collect();
    let filter = args.iter().find(|a| !a.starts_with('-'));
    if args.iter().any(|a| a == "--list") {
        println!("{name}: test");
    } else if filter.is_none_or(|f| name.contains(f.as_str())) {
        both_sides_leave_and_recover_the_same_at_each_durable_write();
        println!("test {name} ... ok");
    }
}
