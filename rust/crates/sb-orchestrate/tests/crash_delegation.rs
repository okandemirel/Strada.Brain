//! A delegation of the port and one of the original, each killed at the same durable write, and
//! each side then delegating again over what either left (`sb_replay::shadow`). With no harness:
//! the test binary is also the port's side, run as a process of its own. Needs `node` and the
//! repository's `node_modules`.
#![allow(clippy::unwrap_used)]

#[path = "replay_delegation.rs"]
#[allow(dead_code, unused_imports)]
mod world;

use std::cell::RefCell;
use std::io::BufRead;
use std::rc::Rc;

use sb_js::json::{self, Object, Value};
use sb_replay::shadow::{Bench, Crash, Input, Matrix, Seed, Side};

/// Set in a process that is to be the port's side.
const ROLE: &str = "SB_CRASH_ROLE";

/// What `fixtures/sb-orchestrate/W8-DEL1/driver.ts` does.
fn port_side() {
    sb_sqlite::on_statement(sb_replay::crash::sql_point);
    // The log's console lines carry the clock: only the answers go out.
    sb_log::logger::create_logger_with_console("error", "/dev/null", Box::new(std::io::sink()))
        .unwrap();
    for line in std::io::stdin().lock().lines() {
        let request = json::parse(&line.unwrap()).unwrap();
        let words = request.as_array().unwrap();
        // With the system's separators throughout, as `driver.ts` resolves it.
        let folder = sb_js::path::join(&[&words[0].as_str().unwrap().to_string_lossy()]);
        let scenario = words[1].clone();
        let out: Rc<RefCell<Value>> = Rc::new(RefCell::new(Value::Null));
        let kept = out.clone();
        sb_rt::run(async move {
            sb_rt::use_virtual_time();
            let value = world::scenario(scenario, folder, true).await;
            *kept.borrow_mut() = value;
        })
        .unwrap();
        println!("{}", json::stringify(&out.borrow()).unwrap());
    }
}

/// What a delegation writes: its log, the parent's bill and the preferences its provider manager
/// keeps, with what differs from run to run (the clock, the drawn ids) masked. The rest of
/// `daemon.db` is the storage's own.
fn dump(file: &str) -> Value {
    let connection = sb_sqlite::open_database(file).unwrap();
    let whole = sb_replay::schema::dump(|sql| {
        sb_sqlite::all(&connection, sql, &[])
            .map(|rows| rows.into_iter().map(Value::Object).collect())
    })
    .unwrap();
    // `daemon.db` is the file with a delegation log. Its schema is the storage's own.
    let mut value = match whole.get("tables") {
        Some(tables) if tables.get("delegation_log").is_some() => {
            let mut kept = Object::new();
            for name in ["delegation_log", "budget_entries"] {
                kept.insert(name, tables.get(name).cloned().unwrap_or(Value::Null));
            }
            Value::Object(kept)
        }
        _ => whole.clone(),
    };
    mask(&mut value);
    value
}

fn mask(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(mask),
        Value::Object(object) => {
            for key in [
                "started_at",
                "completed_at",
                "timestamp",
                "updated_at",
                "created_at",
            ] {
                if matches!(object.get(key), Some(Value::Number(_))) {
                    object.insert(key, Value::Number(0.0));
                }
            }
            if object.get("sub_agent_id").is_some() {
                object.insert("sub_agent_id", Value::String("drawn".into()));
            }
            let keys: Vec<_> = object.keys().cloned().collect();
            for key in &keys {
                if let Some(inner) = object.get_mut(key) {
                    mask(inner);
                }
            }
        }
        _ => {}
    }
}

fn matrix(scenario: &str, point: &str, nth: u32) -> Matrix {
    let bench = Bench::new()
        .unwrap()
        .with_databases(Box::new(|file| Ok(dump(file))));
    let line = format!(
        "[\"{}/project\",{scenario}]\n",
        bench.root().replace('\\', r"\\")
    );
    let input = Input {
        stdin: line.into_bytes(),
        files: vec![
            ("home/.strada".to_owned(), Seed::Dir),
            ("project".to_owned(), Seed::Dir),
        ],
        ..Input::default()
    };
    let original = Side::original("rust/fixtures/sb-orchestrate/W8-DEL1/driver.ts");
    let port = Side::new(std::env::current_exe().unwrap()).env(ROLE, "driver");
    bench
        .matrix(&original, &port, &input, &Crash::at(point, nth), &input)
        .unwrap()
}

const COMPLETES: &str = r#"{"calls":[{"type":"code_review"}],"lease":{"written":["a.cs"]}}"#;
const TIMES_OUT: &str = r#"{"calls":[{"type":"code_review"}],"lease":{"written":[]},"types":[{"name":"code_review","tier":"cheap","timeoutMs":5000,"maxIterations":4}],"answers":[{"hang":true}]}"#;
const FAILS_A_FILE: &str =
    r#"{"calls":[{"type":"code_review"}],"lease":{"failed":["a.cs"]},"cap":5}"#;

/// The durable writes of a delegation, in order: the log row, the lease, the two bills of its two
/// provider turns, the publication, the terminal row, the lease's release.
const POINTS: &[(&str, &str, u32)] = &[
    (COMPLETES, "before sql INSERT INTO delegation_log", 1),
    (COMPLETES, "after sql INSERT INTO delegation_log", 1),
    (COMPLETES, "before lease acquire", 1),
    (COMPLETES, "after lease acquire", 1),
    (COMPLETES, "before sql INSERT INTO budget_entries", 1),
    (COMPLETES, "after sql INSERT INTO budget_entries", 1),
    (COMPLETES, "before sql INSERT INTO budget_entries", 2),
    (COMPLETES, "after sql INSERT INTO budget_entries", 2),
    (COMPLETES, "before lease commit", 1),
    (COMPLETES, "after lease commit", 1),
    (COMPLETES, "before sql UPDATE delegation_log", 1),
    (COMPLETES, "after sql UPDATE delegation_log", 1),
    (COMPLETES, "before lease release", 1),
    (COMPLETES, "after lease release", 1),
    (TIMES_OUT, "before sql INSERT INTO budget_entries", 1),
    (TIMES_OUT, "after sql UPDATE delegation_log", 1),
    (FAILS_A_FILE, "before sql UPDATE delegation_log", 1),
    (FAILS_A_FILE, "after sql UPDATE delegation_log", 1),
];

fn both_sides_leave_and_recover_the_same_at_each_durable_write() {
    for &(scenario, point, nth) in POINTS {
        let matrix = matrix(scenario, point, nth);
        // Not an empty agreement: both were killed there.
        assert_eq!(matrix.crashed.exit.signal, Some(9), "{point} #{nth}");
        assert_eq!(matrix.at_crash, [], "{point} #{nth}");
        assert_eq!(matrix.recovered, [], "{point} #{nth}");
        let said = String::from_utf8_lossy(&matrix.recovery.stdout);
        assert!(said.contains("\"rows\":[{"), "{point} #{nth}: {said}");
    }
}

/// The one thing of a harness `cargo test` needs: the names, and a filter.
fn main() {
    if std::env::var_os(ROLE).is_some() {
        port_side();
        return;
    }
    let name = "both_sides_leave_and_recover_the_same_at_each_durable_write";
    let filters: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .collect();
    if std::env::args().any(|a| a == "--list") {
        println!("{name}: test");
        return;
    }
    if filters.is_empty() || filters.iter().any(|f| name.contains(f)) {
        both_sides_leave_and_recover_the_same_at_each_durable_write();
        println!("test {name} ... ok");
    }
}
