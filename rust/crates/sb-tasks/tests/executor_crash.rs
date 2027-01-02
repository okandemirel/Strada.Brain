//! The executor's durable writes: the port and the original are each killed before and after
//! every one of a set of task runs, and what either left is taken over by both
//! (`sb_replay::shadow`), which end with the same rows. With no harness: the test binary is also
//! the port's side. Needs `node` and the repository's `node_modules`.

#![allow(clippy::unwrap_used)]

mod common;
// Only the fakes of the player are used here.
#[allow(dead_code)]
mod executor;

use std::collections::HashMap;
use std::io::BufRead;
use std::rc::Rc;

use sb_contracts::tasks::orchestrator_contract::{IBackgroundExecutor, IOrchestrator};
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::json::{self, Value};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_records::checkpoint_store::TaskCheckpointStore;
use sb_records::tasks::task_storage::TaskStorage;
use sb_replay::object;
use sb_replay::shadow::{Bench, Crash, Input, Seed, Side};
use sb_sqlite::Db;
use sb_tasks::tasks::background_executor::{BackgroundExecutor, BackgroundExecutorOptions};
use sb_tasks::tasks::task_manager::{SubmitOptions, TaskManager};

use executor::fakes::{Admitter, Orchestrator, Runners, Scene, Scripts};

/// Set in a process that is to be the port's side, and in one that is to name its writes.
const ROLE: &str = "SB_CRASH_ROLE";
const LIST: &str = "SB_CRASH_LIST";
/// The instant both sides' clocks start at.
const START: f64 = 3_823_574_400_000.0;

fn set_clock(at: f64) {
    let behind = at - sb_rt::date_now();
    assert!(behind >= 0.0, "the clock only goes forward");
    sb_rt::pass_virtual_time(behind as u64);
}

type Booted = (
    Rc<TaskManager>,
    BackgroundExecutor,
    Rc<TaskCheckpointStore>,
    Rc<GoalStorage>,
    Rc<TaskStorage>,
);

fn boot(root: &str) -> Booted {
    // Outside the compared folders.
    let log = std::env::temp_dir().join(format!("w8-crash-{}.log", std::process::id()));
    sb_log::logger::create_logger_with_console(
        "error",
        &log.to_string_lossy(),
        Box::new(std::io::sink()),
    )
    .unwrap();
    let db = Db::spawn().unwrap();
    let storage = Rc::new(TaskStorage::new(db.clone(), format!("{root}/tasks.db")));
    storage.initialize().unwrap();
    let mut goals =
        GoalStorage::new(db.clone(), format!("{root}/goals.db")).with_strada_home(root.to_owned());
    goals.initialize().unwrap();
    let goals = Rc::new(goals);
    let mut checkpoints = TaskCheckpointStore::new(db, format!("{root}/checkpoints.db"))
        .with_strada_home(root.to_owned());
    checkpoints.initialize().unwrap();
    let scene = Rc::new(Scene {
        trace: executor::Trace::default(),
        dir: root.to_owned(),
        root: None,
        start: START,
    });
    let setup = json::parse(
        r#"{"runs":{"[c]":[{"status":"failed","reason":"boom","text":"boom"}]},"admission":{"[g]":[{"supervisor":{"success":true,"succeeded":1,"output":"built","tree":{"root":"goal_r","nodes":[{"id":"n1","task":"first"}]}}}]}}"#,
    )
    .unwrap();
    let orchestrator: Rc<dyn IOrchestrator> = Rc::new(Orchestrator {
        admitter: Some(Rc::new(Admitter {
            scene: scene.clone(),
            scripts: Scripts::new(&setup, "admission"),
        })),
    });
    let mut options = BackgroundExecutorOptions::new(
        orchestrator,
        ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
    );
    options.goal_storage = Some(goals.clone());
    options.runners = Some(Rc::new(Runners {
        scene,
        scripts: Rc::new(Scripts::new(&setup, "runs")),
    }));
    let executor = BackgroundExecutor::new(options);
    let manager = TaskManager::new(
        storage.clone(),
        Rc::new(executor.clone()) as Rc<dyn IBackgroundExecutor>,
        Some(goals.clone()),
    );
    executor.set_task_manager(manager.clone());
    let checkpoints = Rc::new(checkpoints);
    manager.set_checkpoint_store(checkpoints.clone());
    (manager, executor, checkpoints, goals, storage)
}

/// Raises the crash points; on request names each write first.
fn statement(phase: &str, sql: &str) {
    let verb = sql.split_whitespace().next().unwrap_or_default();
    if phase == "before"
        && matches!(verb, "INSERT" | "UPDATE" | "DELETE" | "REPLACE")
        && std::env::var_os(LIST).is_some()
    {
        let words: Vec<&str> = sql.split_whitespace().collect();
        eprintln!("sql {}", words.join(" "));
    }
    sb_replay::crash::sql_point(phase, sql);
}

/// What `fixtures/sb-tasks/W8-TSK2/crash-driver.ts` does.
fn port_side() {
    sb_sqlite::on_statement(statement);
    sb_rt::run(async {
        sb_rt::use_virtual_time();
        set_clock(START);
        let mut process = None;
        for line in std::io::stdin().lock().lines() {
            let request = json::parse(&line.unwrap()).unwrap();
            let words = request.as_array().unwrap();
            let op = words[0].as_str().unwrap().to_string_lossy();
            match op.as_str() {
                "boot" => {
                    process = Some(boot(&words[1].as_str().unwrap().to_string_lossy()));
                }
                "submit" => {
                    let options = SubmitOptions {
                        force_shared_planning: Some(true),
                        ..SubmitOptions::default()
                    };
                    let (manager, ..) = process.as_ref().unwrap();
                    manager
                        .submit("c1", "web", words[1].as_str().unwrap(), options)
                        .unwrap();
                }
                "recover" => process.as_ref().unwrap().0.recover_on_startup().unwrap(),
                "advance" => {
                    sb_rt::sleep(sb_replay::to_number(&words[1])).await;
                    for _ in 0..16 {
                        sb_rt::set_immediate().await;
                    }
                }
                other => panic!("an operation the port's side does not have: {other}"),
            }
            println!(
                "{}",
                json::stringify(&object([("ok", Value::Null)])).unwrap()
            );
        }
        // The process ends by itself: the stores close their files, as better-sqlite3 does at
        // exit. The executor and the manager hold each other until then.
        if let Some((manager, executor, checkpoints, goals, storage)) = process.take() {
            executor.abandon_timers();
            executor.abandon_task_manager();
            drop(manager);
            // Windows keeps the `-wal` of a store the exit finds open.
            #[cfg(windows)]
            {
                checkpoints.close_shared().unwrap();
                goals.close_shared().unwrap();
                storage.close().unwrap();
            }
            #[cfg(not(windows))]
            drop((checkpoints, goals, storage));
        }
    })
    .unwrap();
}

/// Task ids are random on both sides: each cell, plain or as hex of its bytes, names them alike.
fn mask(value: &Value) -> Value {
    fn ids(text: &str) -> Option<String> {
        let mut parts = text.split("task_");
        let mut out = parts.next().unwrap_or_default().to_owned();
        let mut found = false;
        for part in parts {
            let digits = part.chars().take(8).filter(char::is_ascii_hexdigit).count();
            if digits == 8 {
                out.push_str("task_X");
                out.extend(part.chars().skip(8));
                found = true;
            } else {
                out.push_str("task_");
                out.push_str(part);
            }
        }
        found.then_some(out)
    }
    fn unhex(text: &str) -> Option<String> {
        if text.chars().count() < 20 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let digits: Vec<u32> = text.chars().filter_map(|c| c.to_digit(16)).collect();
        let (pairs, rest) = digits.as_chunks::<2>();
        if !rest.is_empty() {
            return None;
        }
        let bytes = pairs
            .iter()
            .map(|pair| u8::try_from(pair[0] * 16 + pair[1]).unwrap_or_default())
            .collect();
        String::from_utf8(bytes).ok()
    }
    match value {
        Value::String(s) => {
            let text = s.to_string_lossy();
            let plain = unhex(&text).unwrap_or_else(|| text.clone());
            ids(&plain).map_or_else(|| value.clone(), |masked| masked.as_str().into())
        }
        Value::Array(items) => Value::Array(items.iter().map(mask).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| match (k.to_string_lossy().as_str(), mask(v)) {
                    // The dump orders rows by their cells, so by the random id too.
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

fn dump(file: &str) -> Result<Value, String> {
    let connection = sb_sqlite::open_database(file).map_err(|e| e.to_string())?;
    let dumped = sb_replay::schema::dump(|sql| {
        sb_sqlite::all(&connection, sql, &[])
            .map(|rows| rows.into_iter().map(Value::Object).collect())
    })
    .map_err(|e| e.to_string())?;
    Ok(mask(&dumped))
}

fn both_sides_leave_and_recover_the_same_at_each_durable_write() {
    let bench = Bench::new().unwrap().with_databases(Box::new(dump));
    let boot = format!(
        "[\"boot\",\"{}/home\"]\n",
        bench.root().replace('\\', r"\\")
    );
    let told = |lines: &str| Input {
        stdin: format!("{boot}{lines}").into_bytes(),
        files: vec![("home".to_owned(), Seed::Dir)],
        ..Input::default()
    };
    // A run that completes, a supervisor run with a goal tree, and one that ends blocked.
    let writes = told(concat!(
        "[\"submit\",\"[a] do it\"]\n[\"advance\",100]\n",
        "[\"submit\",\"[g] build it\"]\n[\"advance\",100]\n",
        "[\"submit\",\"[c] break it\"]\n[\"advance\",100]\n",
    ));
    let recovery = told("[\"recover\"]\n[\"advance\",100]\n[\"advance\",200000]\n");
    let original = Side::original("rust/fixtures/sb-tasks/W8-TSK2/crash-driver.ts");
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
        .filter_map(|l| l.strip_prefix("sql "))
        .map(str::to_owned)
        .collect();
    assert!(order.len() > 10, "{order:?}");
    println!("{} durable writes:", order.len());
    for write in &order {
        println!("  {write}");
    }

    let mut seen: HashMap<&str, u32> = HashMap::new();
    let mut wrong = Vec::new();
    for (at, write) in order.iter().enumerate() {
        let nth = seen.entry(write).or_default();
        *nth += 1;
        for phase in ["before", "after"] {
            let point = format!("{phase} sql {write}");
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
            if !matrix.at_crash.is_empty() || !matrix.recovered.is_empty() {
                wrong.push(format!(
                    "{what}\n at crash: {:?}\n recovered: {:?}",
                    matrix.at_crash.first(),
                    matrix.recovered.first()
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} points differ: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(5)]
    );
}

/// The one thing of a harness `cargo test` needs: the names, and a filter.
fn main() {
    if std::env::var_os(ROLE).is_some() {
        return port_side();
    }
    let name = "both_sides_leave_and_recover_the_same_at_each_durable_write";
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--list") {
        println!("{name}: test");
        return;
    }
    if args
        .iter()
        .any(|a| !a.starts_with('-') && !name.contains(a.as_str()))
    {
        return;
    }
    both_sides_leave_and_recover_the_same_at_each_durable_write();
    println!("test {name} ... ok");
}
