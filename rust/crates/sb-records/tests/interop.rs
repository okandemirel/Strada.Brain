//! The original store in a Node process and the port in this one, on the same files
//! (`rust/fixtures/sb-records/driver.ts`). Needs `node` and the repository's `node_modules`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use common::{TempDir, dump, fixture, ready};
use sb_js::json::{self, Value};
use sb_records::checkpoint_store::{Checkpoint, CheckpointStage, TaskCheckpointStore};
use sb_sqlite::{Db, acquire_maintenance_exclusion};

/// The driver process, stopped with the value that holds it.
struct Node {
    child: Child,
    input: ChildStdin,
    replies: Receiver<String>,
}

impl Node {
    /// With `home` as its Strada home, a throwaway `HOME` and no network.
    fn start(dir: &TempDir) -> Self {
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let repository = sb_log::node_fs::canonicalize(repository).unwrap();
        let sandbox = repository.join("rust/crates/sb-replay/node/sandbox.mjs");
        let own_home = dir.join("node-home");
        fs::create_dir_all(&own_home).unwrap();
        let mut child = Command::new("node")
            .args(["--import", "tsx", "--import"])
            .arg(format!("file://{}", sandbox.to_str().unwrap()))
            .arg(fixture("driver.ts"))
            .current_dir(&repository)
            .env_clear()
            // Node does not start on Windows without `SystemRoot`.
            .envs(std::env::vars_os().filter(|(name, _)| {
                cfg!(windows)
                    && ["SystemRoot", "TEMP", "TMP"]
                        .iter()
                        .any(|n| name.eq_ignore_ascii_case(n))
            }))
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", &own_home)
            .env("USERPROFILE", &own_home)
            .env("TMPDIR", &own_home)
            .env("STRADA_HOME", dir.join("home"))
            .env("TZ", "UTC")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("node is needed to run the original beside the port");
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let (send, replies) = channel();
        std::thread::spawn(move || {
            for line in output.lines() {
                if send.send(line.unwrap()).is_err() {
                    return;
                }
            }
        });
        Node {
            child,
            input,
            replies,
        }
    }

    fn send(&mut self, operation: &str, args: &[Value]) {
        let mut line = vec![Value::from(operation)];
        line.extend_from_slice(args);
        writeln!(self.input, "{}", text(&Value::Array(line))).unwrap();
    }

    fn reply(&mut self) -> Result<Value, String> {
        let line = self
            .replies
            .recv_timeout(Duration::from_secs(300))
            .expect("the driver answered nothing");
        let reply = json::parse(&line).unwrap();
        match reply.get("err").and_then(Value::as_str) {
            Some(error) => Err(error.to_string_lossy()),
            None => Ok(reply.get("ok").unwrap().clone()),
        }
    }

    fn ask(&mut self, operation: &str, args: &[Value]) -> Value {
        self.send(operation, args);
        self.reply().unwrap()
    }

    fn refusal(&mut self, operation: &str, args: &[Value]) -> String {
        self.send(operation, args);
        self.reply().unwrap_err()
    }
}

impl Node {
    /// Sends the last request and waits for the process to be gone.
    fn end(mut self, operation: &str) {
        self.send(operation, &[]);
        let status = self.child.wait().unwrap();
        assert!(status.success(), "{status}");
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn text(value: &Value) -> String {
    json::stringify(value).unwrap()
}

fn store(db: &Db, dir: &TempDir, name: &str) -> TaskCheckpointStore {
    TaskCheckpointStore::new(db.clone(), dir.join(name)).with_strada_home(dir.join("home"))
}

fn checkpoints(source: &str) -> Vec<Checkpoint> {
    json::parse(source)
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|c| Checkpoint::from_object(c.as_object().unwrap().clone()))
        .collect()
}

/// Every field, and the values the two languages could store differently.
const ROWS: &str = r#"[
  {"taskId":"full","chatId":"chat-1","userId":"user-A","channelType":"web","conversationId":"conv",
   "timestamp":1780000000000,"stage":"budget_exceeded","lastUserMessage":"é🎮 \u0000 \ud800 end",
   "lastToolCall":{"toolName":"t","args":{"b":1,"a":[null,1e21,-1e-7]},"error":"no"},
   "touchedFiles":["a.cs","b.cs"],"changeReviewId":"9f3a","budgetState":{"used":1.5,"budget":2},
   "inferredIntent":"x","extra":{"kept":true}},
  {"taskId":"fraction","chatId":"chat-1","timestamp":1.5,"stage":"manual_pause","lastUserMessage":"","touchedFiles":[]},
  {"taskId":"negative zero","chatId":"chat-1","timestamp":-0,"stage":"manual_pause","lastUserMessage":"m","touchedFiles":[]},
  {"taskId":"large","chatId":"chat-1","timestamp":1e21,"stage":"provider_failed","lastUserMessage":"m","touchedFiles":[]},
  {"taskId":"lone\udc00","chatId":"chat\ud800","userId":"","timestamp":7,"stage":"other","lastUserMessage":"m","touchedFiles":[]}
]"#;

fn save(store: &TaskCheckpointStore, source: &str) {
    for checkpoint in checkpoints(source) {
        ready(store.save(&checkpoint)).unwrap();
    }
}

fn shown(store: &TaskCheckpointStore, task: &str) -> String {
    let found = ready(store.load_by_task_id(&task.into())).unwrap().unwrap();
    text(&Value::Object(found.into_object()))
}

#[test]
fn the_same_saves_leave_the_same_database_in_both() {
    let dir = TempDir::new();
    let db = Db::spawn().unwrap();
    let mut node = Node::start(&dir);
    node.ask("init", &[dir.join("node.db").into()]);
    let mut own = store(&db, &dir, "rust.db");
    own.initialize().unwrap();

    node.ask("save", &[json::parse(ROWS).unwrap()]);
    save(&own, ROWS);

    let theirs = node.ask("dump", &[]);
    assert_eq!(text(&dump(&dir.join("rust.db"))), text(&theirs));
    // Not an empty agreement.
    assert!(text(&theirs).contains("idx_checkpoints_chat_user_ts"));
    assert!(text(&theirs).contains("negative zero"));
}

#[test]
fn each_reads_what_the_other_wrote_while_both_hold_the_file_open() {
    let dir = TempDir::new();
    let db = Db::spawn().unwrap();
    let mut node = Node::start(&dir);
    node.ask("init", &[dir.join("one.db").into()]);
    let mut own = store(&db, &dir, "one.db");
    own.initialize().unwrap();

    node.ask("save", &[json::parse(ROWS).unwrap()]);
    for task in ["full", "fraction", "negative zero", "large"] {
        let theirs = node.ask("load", &[task.into()]);
        assert_eq!(shown(&own, task), text(&theirs), "{task}");
    }
    let mine = ROWS.replace(r#""taskId":""#, r#""taskId":"r-"#);
    save(&own, &mine);
    for task in ["r-full", "r-fraction", "r-negative zero", "r-large"] {
        let theirs = node.ask("load", &[task.into()]);
        assert_eq!(shown(&own, task), text(&theirs), "{task}");
    }
    assert_eq!(
        text(&dump(&dir.join("one.db"))),
        text(&node.ask("dump", &[]))
    );
}

/// A run, two of its steps, and a task whose id only begins the same way.
fn run_rows() -> String {
    let rows = ["run", "run:step", "run:step:sub", "run2"].map(|id| {
        format!(
            r#"{{"taskId":"{id}","chatId":"chat-1","timestamp":7,"stage":"manual_pause","lastUserMessage":"m","touchedFiles":[]}}"#
        )
    });
    format!("[{}]", rows.join(","))
}

#[test]
fn each_clears_a_run_the_other_wrote() {
    let dir = TempDir::new();
    let db = Db::spawn().unwrap();
    let mut node = Node::start(&dir);
    let ids = |file: &str| {
        let connection = sb_sqlite::open_database(&dir.join(file)).unwrap();
        let sql = "SELECT task_id FROM task_checkpoints ORDER BY task_id";
        let rows = sb_sqlite::all(&connection, sql, &[]).unwrap();
        rows.iter()
            .map(|row| {
                let id = row.get("task_id").and_then(Value::as_str);
                id.unwrap().to_string_lossy()
            })
            .collect::<Vec<_>>()
    };

    node.ask("init", &[dir.join("node.db").into()]);
    node.ask("save", &[json::parse(&run_rows()).unwrap()]);
    assert_eq!(ids("node.db").len(), 4);
    let mut own = store(&db, &dir, "node.db");
    own.initialize().unwrap();
    ready(own.clear_run(&"run".into())).unwrap();
    assert_eq!(ids("node.db"), ["run2"]);
    let by_port = text(&node.ask("dump", &[]));
    node.ask("close", &[]);

    let mut own = store(&db, &dir, "rust.db");
    own.initialize().unwrap();
    save(&own, &run_rows());
    assert_eq!(ids("rust.db").len(), 4);
    node.ask("init", &[dir.join("rust.db").into()]);
    node.ask("clearRun", &["run".into()]);
    assert_eq!(ids("rust.db"), ["run2"]);
    assert_eq!(text(&dump(&dir.join("rust.db"))), by_port);
}

#[test]
fn both_write_at_once_and_neither_is_refused() {
    const LEAST: u32 = 200;
    let dir = TempDir::new();
    let db = Db::spawn().unwrap();
    let mut node = Node::start(&dir);
    node.ask("init", &[dir.join("one.db").into()]);
    let mut own = store(&db, &dir, "one.db");
    own.initialize().unwrap();
    let reader = sb_sqlite::open_database(&dir.join("one.db")).unwrap();
    let count = |chat: &str| {
        let found = sb_sqlite::get(
            &reader,
            "SELECT COUNT(*) AS n FROM task_checkpoints WHERE chat_id = ?",
            &[chat.into()],
        );
        found
            .unwrap()
            .unwrap()
            .get("n")
            .unwrap()
            .as_number()
            .unwrap()
    };
    let save = |task: String, chat: &str, timestamp: u32| {
        let checkpoint = Checkpoint::new(
            task,
            chat,
            f64::from(timestamp),
            CheckpointStage::ManualPause,
            "rust",
            Vec::new(),
        );
        ready(own.save(&checkpoint)).unwrap();
    };

    node.send(
        "burst",
        &["node".into(), "rust".into(), f64::from(LEAST).into()],
    );
    // As `burst` in the driver does.
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut i = 0_u32;
    while i < LEAST || count("node") < f64::from(LEAST) {
        assert!(
            Instant::now() < deadline,
            "the other side never wrote {LEAST} rows"
        );
        if i < LEAST {
            save(format!("rust-{i}"), "rust", i);
        }
        save("both".to_owned(), "shared", 0);
        i += 1;
    }
    node.reply().unwrap();

    assert_eq!(count("rust"), f64::from(LEAST));
    assert_eq!(count("node"), f64::from(LEAST));
    assert_eq!(count("shared"), 1.0);
    let integrity = text(&node.ask("integrity", &[]));
    assert_eq!(integrity, r#"[{"integrity_check":"ok"}]"#);
    assert_eq!(
        text(&dump(&dir.join("one.db"))),
        text(&node.ask("dump", &[]))
    );
}

#[test]
fn a_deeply_nested_checkpoint_of_either_side_is_read_by_the_other() {
    let dir = TempDir::new();
    let db = Db::spawn().unwrap();
    let mut node = Node::start(&dir);
    node.ask("init", &[dir.join("one.db").into()]);
    let mut own = store(&db, &dir, "one.db");
    own.initialize().unwrap();
    const DEPTH: u32 = 100_000;

    node.ask("saveDeep", &["node".into(), f64::from(DEPTH).into()]);
    let mine = shown(&own, "node");
    assert!(sb_js::len16(&mine) > 2 * DEPTH as usize);
    let summed = |mine: &str| {
        let tail = sb_js::slice16(mine, -60, None).into_owned();
        text(&Value::Array(vec![
            (sb_js::len16(mine) as f64).into(),
            tail.into(),
        ]))
    };
    assert_eq!(text(&node.ask("loadDeep", &["node".into()])), summed(&mine));

    let deep = (0..DEPTH).fold(Value::from("leaf"), |inner, _| Value::Array(vec![inner]));
    let mut checkpoint = Checkpoint::new(
        "rust",
        "deep",
        1.0,
        CheckpointStage::ManualPause,
        "m",
        Vec::new(),
    );
    checkpoint.set("deep", deep);
    ready(own.save(&checkpoint)).unwrap();
    let mine = shown(&own, "rust");
    assert_eq!(text(&node.ask("loadDeep", &["rust".into()])), summed(&mine));
}

fn files(dir: &str) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// The port's side of an exit without `close`, in a process of its own.
fn save_and_leave(folder: &str, by_exit: bool) {
    let db = Db::spawn().unwrap();
    let mut own = TaskCheckpointStore::new(db.clone(), format!("{folder}/cp.db"))
        .with_strada_home(format!("{folder}/no-home"));
    own.initialize().unwrap();
    save(&own, ROWS);
    if by_exit {
        std::process::exit(0);
    }
}

/// Neither calls `close`. Running out of work closes the database in both; `process.exit` and
/// `std::process::exit` leave the log beside it in both.
#[test]
fn an_exit_without_close_leaves_the_same_files_in_both() {
    const FOLDER: &str = "SB_LEAVE_FOLDER";
    const BY_EXIT: &str = "SB_LEAVE_BY_EXIT";
    if let Ok(folder) = std::env::var(FOLDER) {
        save_and_leave(&folder, std::env::var_os(BY_EXIT).is_some());
        return;
    }
    let dir = TempDir::new();
    let folder = |name: &str| {
        let path = dir.join(name);
        fs::create_dir(&path).unwrap();
        path
    };
    for (how, by_exit, left) in [
        ("leave", false, vec!["cp.db"]),
        ("exit", true, vec!["cp.db", "cp.db-shm", "cp.db-wal"]),
    ] {
        let theirs = folder(&format!("node-{how}"));
        let mut node = Node::start(&dir);
        node.ask("init", &[format!("{theirs}/cp.db").into()]);
        node.ask("save", &[json::parse(ROWS).unwrap()]);
        assert_eq!(files(&theirs), ["cp.db", "cp.db-shm", "cp.db-wal"]);
        node.end(how);
        assert_eq!(files(&theirs), left, "node, {how}");

        let own = folder(&format!("rust-{how}"));
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "an_exit_without_close_leaves_the_same_files_in_both",
            ])
            .env(FOLDER, &own)
            .stdout(Stdio::null());
        if by_exit {
            child.env(BY_EXIT, "1");
        }
        assert!(child.status().unwrap().success());
        assert_eq!(files(&own), left, "rust, {how}");
        // The rows are there whoever opens the file next, with the log or without it.
        for side in [&theirs, &own] {
            assert!(text(&dump(&format!("{side}/cp.db"))).contains("negative zero"));
        }
    }
}

/// `legacy.db` was written by the store as it was before there was a `user_id` column.
#[test]
fn a_historical_database_ends_up_the_same_whoever_opens_it() {
    let dir = TempDir::new();
    let db = Db::spawn().unwrap();
    let copy = |name: &str| {
        fs::copy(fixture("legacy.db"), dir.join(name)).unwrap();
        dir.join(name)
    };
    assert!(!text(&dump(&copy("untouched.db"))).contains("user_id"));

    let mut node = Node::start(&dir);
    // Each alone, then the second after the first, in both orders.
    node.ask("init", &[copy("node.db").into()]);
    let by_node = text(&node.ask("dump", &[]));
    node.ask("close", &[]);
    assert!(by_node.contains("user_id"));

    let open = |name: &str| {
        let mut own = store(&db, &dir, name);
        own.initialize().unwrap();
        own
    };
    copy("rust.db");
    drop(open("rust.db"));
    assert_eq!(text(&dump(&dir.join("rust.db"))), by_node);

    copy("node-first.db");
    node.ask("init", &[dir.join("node-first.db").into()]);
    let second = open("node-first.db");
    assert_eq!(text(&dump(&dir.join("node-first.db"))), by_node);
    assert_eq!(
        shown(&second, "legacy-1"),
        text(&node.ask("load", &["legacy-1".into()]))
    );
    node.ask("close", &[]);

    copy("rust-first.db");
    let first = open("rust-first.db");
    node.ask("init", &[dir.join("rust-first.db").into()]);
    assert_eq!(text(&node.ask("dump", &[])), by_node);
    assert_eq!(
        shown(&first, "legacy-3"),
        text(&node.ask("load", &["legacy-3".into()]))
    );
}

#[test]
fn either_side_holding_the_maintenance_lock_keeps_the_other_out() {
    let dir = TempDir::new();
    let db = Db::spawn().unwrap();
    let mut node = Node::start(&dir);
    let holds = |pid: u32| {
        format!(
            "(restore) holds {} as pid {pid} ",
            // `path.join`, with the separator of the system.
            sb_js::path::join(&[&dir.join("home"), "maintenance.lock"])
        )
    };

    node.ask("acquire", &[dir.join("home").into()]);
    let mut own = store(&db, &dir, "one.db");
    let refused = own.initialize().unwrap_err().to_string();
    assert!(refused.contains(&holds(node.child.id())), "{refused}");
    node.ask("release", &[]);
    let mut own = store(&db, &dir, "one.db");
    own.initialize().unwrap();
    own.close().unwrap();

    let mut held = acquire_maintenance_exclusion(&dir.join("home"), "restore").unwrap();
    let refused = node.refusal("init", &[dir.join("one.db").into()]);
    assert!(refused.contains(&holds(std::process::id())), "{refused}");
    held.release().unwrap();
    node.ask("init", &[dir.join("one.db").into()]);
}
