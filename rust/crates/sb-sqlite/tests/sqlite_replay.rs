//! Cases recorded from better-sqlite3, `memory/unified/sqlite-pragmas.ts` and the maintenance
//! lock of `core/database-backup.ts` (`rust/fixtures/sb-sqlite/record.ts`).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::path::Path;

use common::{TempDir, fixture};
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, object, replay, to_number};
use sb_sqlite::{
    Connection, Db, DbError, MaintenanceExclusion, SqliteProfile, acquire_maintenance_exclusion,
    all, assert_no_maintenance_exclusion, configure_sqlite_pragmas, exec, open_database, pragma,
    run, validate_and_repair_sqlite,
};

/// An input as the recording script held it: `{"$js": ...}` back to its value.
fn decode(value: &Value) -> Value {
    match value {
        Value::Object(o) if o.get("$js").is_some() => match o.get("$js").and_then(Value::as_str) {
            Some(s) if *s == "undefined" => Value::Undefined,
            _ => Value::Number(to_number(value)),
        },
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), decode(v))).collect()),
        Value::Array(a) => Value::Array(a.iter().map(decode).collect()),
        other => other.clone(),
    }
}

fn argument(case: &Case, i: usize) -> Value {
    case.input
        .as_array()
        .and_then(|args| args.get(i))
        .map_or(Value::Undefined, decode)
}

fn utf8(value: &Value) -> String {
    value.as_str().unwrap().to_utf8().unwrap()
}

struct Root(TempDir);

impl Root {
    fn clean(&self, message: &str) -> String {
        let mut message = message.replace(self.0.path(), "$T");
        // The recording is of a system whose `path.join` writes `/`.
        if cfg!(windows) && message.contains("$T") {
            message = message.replace('\\', "/");
        }
        message.replace(&format!("pid {}", std::process::id()), "pid $PID")
    }

    fn attempt(&self, result: Result<Value, DbError>) -> Value {
        match result {
            Ok(value) => object([("ok", value)]),
            Err(e) => object([(
                "err",
                object([
                    ("name", e.name().into()),
                    ("message", self.clean(e.message()).into()),
                    ("code", e.code().map_or(Value::Null, Value::from)),
                ]),
            )]),
        }
    }

    fn entries(&self, relative: &str) -> Value {
        let mut names: Vec<String> = fs::read_dir(self.0.join(relative))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names.into()
    }
}

fn rows(found: Vec<Object>) -> Value {
    Value::Array(found.into_iter().map(Value::Object).collect())
}

fn done(_: ()) -> Value {
    Value::Undefined
}

/// `statement.reader ? statement.all() : database.exec(sql)`.
fn statement(connection: &Connection, sql: &str) -> Result<Value, DbError> {
    if connection.prepare(sql)?.column_count() > 0 {
        all(connection, sql, &[]).map(rows)
    } else {
        exec(connection, sql).map(done)
    }
}

fn statements(root: &Root, case: &Case) -> Value {
    let connection = open_database(&root.0.join("x.db")).unwrap();
    let out: Vec<Value> = argument(case, 0)
        .as_array()
        .unwrap()
        .iter()
        .map(|sql| root.attempt(statement(&connection, &utf8(sql))))
        .collect();
    Value::Array(out)
}

fn profile(root: &Root, case: &Case) -> Value {
    let name = utf8(&argument(case, 0));
    let profile = SqliteProfile::ALL
        .into_iter()
        .find(|p| p.name() == name)
        .unwrap();
    let target = match utf8(&argument(case, 1)).as_str() {
        "file" => root.0.join("x.db"),
        other => other.to_owned(),
    };
    let connection = open_database(&target).unwrap();
    configure_sqlite_pragmas(&connection, &target, profile, &root.0.join("home")).unwrap();
    let values: Vec<Value> = [
        "journal_mode",
        "synchronous",
        "cache_size",
        "temp_store",
        "busy_timeout",
        "foreign_keys",
    ]
    .into_iter()
    .map(|name| {
        let row = pragma(&connection, name).unwrap().remove(0);
        row.iter().next().unwrap().1.clone()
    })
    .collect();
    Value::Array(values)
}

const SHOW: [&str; 5] = ["a", "b", "c", "d", "e"];

fn bind(root: &Root, case: &Case) -> Value {
    let value = argument(case, 0);
    let connection = open_database(":memory:").unwrap();
    exec(
        &connection,
        "CREATE TABLE t (a TEXT, b INTEGER, c REAL, d, e NUMERIC)",
    )
    .unwrap();
    let show = SHOW
        .map(|c| format!("typeof({c}) || ':' || quote({c}) || ':' || hex({c}) AS {c}"))
        .join(", ");
    let five = vec![value.clone(); 5];
    Value::Array(vec![
        root.attempt(
            run(&connection, "INSERT INTO t VALUES (?, ?, ?, ?, ?)", &five)
                .map(|changes| Value::Number(changes as f64)),
        ),
        root.attempt(all(&connection, &format!("SELECT {show} FROM t"), &[]).map(rows)),
        root.attempt(sb_sqlite::get(&connection, "SELECT ? AS v", &[value]).map(one)),
    ])
}

fn one(row: Option<Object>) -> Value {
    row.map_or(Value::Undefined, Value::Object)
}

fn arguments(root: &Root, case: &Case) -> Value {
    let connection = open_database(":memory:").unwrap();
    let params = argument(case, 0);
    root.attempt(
        sb_sqlite::get(
            &connection,
            "SELECT ? AS a, ? AS b",
            params.as_array().unwrap(),
        )
        .map(one),
    )
}

fn read(root: &Root, case: &Case) -> Value {
    let connection = open_database(":memory:").unwrap();
    root.attempt(all(&connection, &utf8(&argument(case, 0)), &[]).map(rows))
}

fn fails(root: &Root, case: &Case) -> Value {
    let connection = open_database(":memory:").unwrap();
    exec(&connection, &utf8(&argument(case, 0))).unwrap();
    let sql = utf8(&argument(case, 1));
    let result = connection
        .prepare(&sql)
        .map(|s| s.column_count() > 0)
        .map_err(DbError::from)
        .and_then(|reader| {
            if reader {
                all(&connection, &sql, &[]).map(rows)
            } else {
                run(&connection, &sql, &[]).map(|n| Value::Number(n as f64))
            }
        });
    root.attempt(result)
}

fn busy(root: &Root) -> Value {
    let file = root.0.join("x.db");
    let holder = open_database(&file).unwrap();
    exec(&holder, "CREATE TABLE t (x); BEGIN EXCLUSIVE").unwrap();
    let other = open_database(&file).unwrap();
    pragma(&other, "busy_timeout = 0").unwrap();
    let out =
        root.attempt(run(&other, "INSERT INTO t VALUES (1)", &[]).map(|n| Value::Number(n as f64)));
    exec(&holder, "ROLLBACK").unwrap();
    out
}

fn open(db: &Db, root: &Root, case: &Case) -> Value {
    fs::write(root.0.join("plain"), "not a database ".repeat(20)).unwrap();
    // A name with a colon is none Windows can make; its case is left out there.
    let colon = if cfg!(windows) { "dir" } else { "dir/a: b" };
    fs::create_dir_all(root.0.join(colon)).unwrap();
    let given = utf8(&argument(case, 0)).replace("$T", root.0.path());
    let opened = root.attempt(db.open(&given).map(|handle| {
        db.close(&handle).unwrap();
        // `db.name` is the name as it was given.
        root.clean(&given).into()
    }));
    Value::Array(vec![opened, root.entries("")])
}

fn lock(root: &Root, case: &Case) -> Value {
    let home = root.0.join("home");
    fs::create_dir(&home).unwrap();
    if let Some(content) = argument(case, 0).as_str() {
        let content = content
            .to_utf8()
            .unwrap()
            .replace("$PID", &std::process::id().to_string());
        fs::write(root.0.join("home/maintenance.lock"), content).unwrap();
    }
    looked_at(root, &home)
}

/// The same, over a lock of nesting too large to write into a case.
fn lock_deep(root: &Root, case: &Case) -> Value {
    let home = root.0.join("home");
    fs::create_dir(&home).unwrap();
    let pid = utf8(&argument(case, 0)).replace("$PID", &std::process::id().to_string());
    let field = utf8(&argument(case, 1));
    let depth = argument(case, 2).as_number().unwrap() as usize;
    let content = format!(
        "{{\"pid\":{pid},\"{field}\":{}\"w\"{}}}",
        "[".repeat(depth),
        "]".repeat(depth)
    );
    fs::write(root.0.join("home/maintenance.lock"), content).unwrap();
    looked_at(root, &home)
}

fn looked_at(root: &Root, home: &str) -> Value {
    let asked = root.attempt(assert_no_maintenance_exclusion(home, "open learning.db").map(done));
    let claimed = root.attempt(
        acquire_maintenance_exclusion(home, "restore")
            .and_then(|mut held| held.release())
            .map(done),
    );
    Value::Array(vec![asked, claimed, root.entries("home")])
}

fn refused_dir(root: &Root, case: &Case) -> Value {
    root.attempt(
        acquire_maintenance_exclusion(&utf8(&argument(case, 0)), "restore")
            .and_then(|mut held| held.release())
            .map(done),
    )
}

/// One statement kept over a change of the schema made by another connection.
fn changed(root: &Root, case: &Case) -> Value {
    let file = root.0.join("x.db");
    let text = |i: usize| utf8(&argument(case, i));
    let (setup, sql, change, first) = (text(0), text(1), text(2), text(3));
    let connection = open_database(&file).unwrap();
    exec(&connection, &setup).unwrap();
    sb_sqlite::check(&connection, &sql).unwrap();
    let mut out = Vec::new();
    if argument(case, 4) == Value::Bool(true) {
        out.push(root.attempt(all(&connection, &sql, &[]).map(rows)));
    }
    let other = open_database(&file).unwrap();
    exec(&other, &change).unwrap();
    drop(other);
    let get = || root.attempt(sb_sqlite::get(&connection, &sql, &[]).map(one));
    let every = || root.attempt(all(&connection, &sql, &[]).map(rows));
    if first == "get" {
        out.push(get());
        out.push(every());
    } else {
        out.push(every());
        out.push(get());
    }
    out.push(root.attempt(pragma(&connection, "table_info(t)").map(rows)));
    Value::Array(out)
}

/// `\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z`, the first one, as `$ISO`.
fn mask_time(text: &str) -> String {
    let mut iso = sb_js::Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", "").unwrap();
    iso.replace(text, "$$ISO").unwrap()
}

fn exclusion(root: &Root, case: &Case) -> Value {
    let mut held: Vec<MaintenanceExclusion> = Vec::new();
    let steps = argument(case, 0);
    let out: Vec<Value> = steps
        .as_array()
        .unwrap()
        .iter()
        .map(|step| {
            let step: Vec<String> = step.as_array().unwrap().iter().map(utf8).collect();
            let at = |i: usize| root.0.join(&step[i]);
            let result = match step[0].as_str() {
                "acquire" => {
                    let purpose = step.get(2).map_or("restore", String::as_str);
                    acquire_maintenance_exclusion(&at(1), purpose).map(|exclusion| {
                        let path = root.clean(exclusion.path()).into();
                        held.push(exclusion);
                        path
                    })
                }
                "release" => held[step[1].parse::<usize>().unwrap()].release().map(done),
                "assert" => assert_no_maintenance_exclusion(&at(1), &step[2]).map(done),
                "write" => {
                    let content = step[2].replace("$PID", &std::process::id().to_string());
                    fs::write(at(1), content).unwrap();
                    Ok(Value::Undefined)
                }
                "remove" => {
                    let _ = fs::remove_file(at(1));
                    Ok(Value::Undefined)
                }
                "exists" => Ok(Path::new(&at(1)).exists().into()),
                "list" => Ok(root.entries(&step[1])),
                "read" => Ok(mask_time(&fs::read_to_string(at(1)).unwrap().replacen(
                    &std::process::id().to_string(),
                    "$PID",
                    1,
                ))
                .into()),
                other => panic!("unknown step {other}"),
            };
            // The time of a claim made here differs from run to run.
            root.attempt(result.map_err(|e| match e {
                DbError::Error(message) => DbError::Error(mask_time(&message)),
                other => other,
            }))
        })
        .collect();
    for mut exclusion in held {
        let _ = exclusion.release();
    }
    Value::Array(out)
}

fn unhex(text: &str) -> Vec<u8> {
    text.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn repair(root: &Root, case: &Case) -> Value {
    let file = root.0.join("x.db");
    fs::write(&file, unhex(&utf8(&argument(case, 0)))).unwrap();
    let profile = match utf8(&argument(case, 1)).as_str() {
        "memory" => SqliteProfile::Memory,
        _ => SqliteProfile::Learning,
    };
    let connection = open_database(&file).unwrap();
    let logger = sb_log::logger().unwrap();
    let before = logger.ring_buffer().len();
    let verdict = root.attempt(Ok(validate_and_repair_sqlite(&connection, profile).into()));
    let warnings: Vec<Value> = logger
        .ring_buffer()
        .split_off(before)
        .into_iter()
        .map(|entry| Value::String(entry.message))
        .collect();
    let after = root.attempt(pragma(&connection, "integrity_check").map(rows));
    Value::Array(vec![verdict, Value::Array(warnings), after])
}

/// Cases whose answer is the system's, left out on Windows: SQLite's Windows layer says
/// `SQLITE_CANTOPEN_ISDIR` of a folder, and no process has pid 1 or -1 there. Listed in
/// `sb-proc/RECORD-W10-WIN1.md`.
const ANSWERS_BY_THE_SYSTEM: [&str; 5] = [
    "open \"$T\"",
    "open \"$T/dir/a: b\"",
    "open with nul \"$T/\\u0000\"",
    "lock 22",
    "lock 24",
];

/// NTFS takes `a: b.db` for the stream ` b.db` of a file `a`, which is all a listing names.
fn as_ntfs_lists_a_colon(case: &mut sb_replay::Case) {
    if case.name != "open \"$T/a: b.db\"" {
        return;
    }
    let Outcome::Ok(recorded) = &case.expect else {
        return;
    };
    let text = sb_js::json::stringify(recorded).unwrap();
    let text = text.replace(r#"["a: b.db","#, r#"["a","#);
    case.expect = Outcome::Ok(sb_js::json::parse(&text).unwrap());
}

#[test]
fn cases_recorded_from_the_original_replay_equal() {
    let logs = TempDir::new();
    sb_log::create_logger("warn", &logs.join("test.log")).unwrap();
    let db = Db::spawn().unwrap();
    let mut cases = sb_replay::load(&fixture("sqlite.json")).unwrap();
    assert!(cases.len() >= 210, "{}", cases.len());
    if cfg!(windows) {
        cases.retain(|case| !ANSWERS_BY_THE_SYSTEM.contains(&case.name.as_str()));
        cases.iter_mut().for_each(as_ntfs_lists_a_colon);
    }
    let report = replay(&cases, |case| {
        let root = Root(TempDir::new());
        Outcome::Ok(match case.op.as_str() {
            "statements" => statements(&root, case),
            "profile" => profile(&root, case),
            "bind" => bind(&root, case),
            "arguments" => arguments(&root, case),
            "read" => read(&root, case),
            "fails" => fails(&root, case),
            "busy" => busy(&root),
            "open" => open(&db, &root, case),
            "lock" => lock(&root, case),
            "lock_deep" => lock_deep(&root, case),
            "refused_dir" => refused_dir(&root, case),
            "changed" => changed(&root, case),
            "exclusion" => exclusion(&root, case),
            "repair" => repair(&root, case),
            other => panic!("unknown operation {other}"),
        })
    });
    assert!(report.failed == 0, "{report}");
}
