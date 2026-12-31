//! Both processes on one file: what the port writes, the original reads and writes on, and the
//! port reads that back.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
mod rec2_common;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use common::{TempDir, dump, fixture};
use rec2_common::tasks::task_value;
use rec2_common::*;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_records::metrics::metrics_types::*;
use sb_records::tasks::chat_work_store::{Outcome, chat_work_store};
use sb_records::tasks::task_storage::TaskStorage;
use sb_verify::agents::write_judge::TrustKind;

/// Sends one request to the original and gives its answer.
fn node(dir: &TempDir, request: &str) -> Value {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let sandbox =
        sb_log::node_fs::canonicalize(repository.join("rust/crates/sb-replay/node/sandbox.mjs"))
            .unwrap();
    let home = dir.join("node-home");
    std::fs::create_dir_all(&home).unwrap();
    let mut child = Command::new("node")
        .args(["--import", "tsx", "--import"])
        .arg(format!("file://{}", sandbox.to_str().unwrap()))
        .arg(fixture("W4-REC2/driver.ts"))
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
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("TMPDIR", &home)
        .env("STRADA_HOME", dir.join("home"))
        .env("TZ", "UTC")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("node is needed to run the original beside the port");
    writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    json::parse(String::from_utf8(output.stdout).unwrap().trim()).unwrap()
}

fn text(value: &str) -> JsString {
    JsString::from(value)
}

fn saved(id: &str, parent: Option<&str>) -> sb_contracts::tasks::types::Task {
    let mut entries = vec![
        ("id", Value::from(id)),
        ("chatId", "c".into()),
        ("channelType", "cli".into()),
        ("userId", "ann".into()),
        ("title", "ü 𝔘".into()),
        ("status", "pending".into()),
        ("prompt", "half \u{0} nul".into()),
        ("createdAt", 10.0.into()),
        ("updatedAt", 10.0.into()),
        ("origin", "user".into()),
        ("userContent", "content".into()),
    ];
    if let Some(parent) = parent {
        entries.push(("parentId", parent.into()));
    }
    rec2_common::tasks::task(&object(entries))
}

#[test]
fn node_reads_what_the_port_wrote_and_the_port_reads_it_back() {
    let dir = TempDir::new();
    let tasks_file = dir.join("data/tasks.db");
    let metrics_file = dir.join("data/learning.db");
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage =
        TaskStorage::new(db.clone(), tasks_file.clone()).with_strada_home(dir.join("home"));
    storage.initialize().unwrap();
    let chat = chat_work_store(&db).unwrap();
    storage.save(&saved("t1", None)).unwrap();
    chat.note("t1", "ann").unwrap();
    storage.save(&saved("t2", Some("t1"))).unwrap();
    storage.add_progress("t2", &text("by the port")).unwrap();
    storage
        .set_verification(
            "t2",
            &text(r#"{"testsGreen":true,"detail":"d","failedTests":["A.B.C"]}"#),
        )
        .unwrap();
    chat.r#use(
        Some("t2"),
        "/p",
        "ann",
        TrustKind::UnkeptDelete,
        true,
        &["a".to_owned()],
    )
    .unwrap();
    chat.settle("t2", Outcome::Completed).unwrap();
    chat.update("t1", |ledger| {
        ledger.changed.push("a.cs".to_owned());
        ledger.own.push(("a.cs".to_owned(), "h".to_owned()));
        ledger.windows = 2;
        ledger.trusted.push((TrustKind::LargeChange, 3));
    })
    .unwrap();

    let numbers =
        MetricsStorage::new(db.clone(), metrics_file.clone()).with_strada_home(dir.join("home"));
    numbers.initialize().unwrap();
    let now = sb_rt::date_now();
    let mut ids = Object::new();
    ids.insert("0", "i1");
    numbers
        .record_task_metric(&TaskMetric {
            id: "m".to_owned(),
            session_id: "s".to_owned(),
            parent_task_id: None,
            task_type: TaskType::Interactive,
            task_description: text("by the port"),
            completion_status: CompletionStatus::Success,
            paor_iterations: 3.0,
            tool_call_count: 4.0,
            instinct_ids: Value::Array(vec!["i1".into(), "i2".into()]),
            instinct_count: 2.0,
            started_at: now - 10.0,
            completed_at: now,
            duration_ms: 10.0,
        })
        .unwrap();
    numbers
        .record_retrieval_metric(&RetrievalMetric {
            id: "r".to_owned(),
            retrieval_time_ms: 5.0,
            candidates_loaded: 4.0,
            instincts_scanned: 3.0,
            scope_filtered: 2.0,
            insights_returned: 1.0,
            recorded_at: now,
        })
        .unwrap();
    let port_tasks = Value::Array(
        ["t2", "t1"]
            .iter()
            .map(|id| task_value(&storage.load(id).unwrap().unwrap()))
            .collect(),
    );
    storage.close().unwrap();
    numbers.close().unwrap();
    let port_dumps = Value::Array(vec![dump(&tasks_file), dump(&metrics_file)]);

    let request = json::stringify(&Value::Array(vec![
        tasks_file.as_str().into(),
        metrics_file.as_str().into(),
    ]))
    .unwrap();
    let reply = node(&dir, &request);
    let ok = reply.get("ok").unwrap_or_else(|| panic!("{reply:?}"));
    let read = ok.get("read").unwrap();
    assert_eq!(read.get("tasks"), Some(&port_tasks));
    let json_of = |key: &str| json::stringify(read.get(key).unwrap()).unwrap();
    assert_eq!(json_of("lineage"), r#"{"root":"t1","sender":"ann"}"#);
    assert_eq!(
        json_of("trust"),
        r#"[{"project":"/p","kind":"unkept-delete","streak":1}]"#
    );
    assert_eq!(
        json_of("ledger"),
        r#"{"changed":["a.cs"],"deleted":[],"created":[],"own":{"a.cs":"h"},"windows":2,"trusted":{"large-change":3}}"#
    );
    assert_eq!(
        read.get("aggregation").and_then(|a| a.get("totalTasks")),
        Some(&Value::Number(1.0))
    );
    assert_eq!(
        read.get("retrievals")
            .and_then(Value::as_array)
            .map(<[_]>::len),
        Some(1)
    );
    assert_eq!(
        read.get("leaderboard")
            .and_then(Value::as_array)
            .map(<[_]>::len),
        Some(2)
    );
    // Opening the files changed nothing: the port's schema is the original's.
    assert_eq!(ok.get("before"), Some(&port_dumps));

    // What Node wrote into the same files.
    storage.initialize().unwrap();
    let by_node = storage.load("t3").unwrap().unwrap();
    assert_eq!(by_node.title, text("by node"));
    assert_eq!(by_node.result, Some(text("done by node")));
    assert_eq!(by_node.attachments.unwrap()[0].data, Some(vec![9, 8, 7, 6]));
    assert_eq!(by_node.progress[0].message, text("node was here"));
    let chat = chat_work_store(&db).unwrap();
    assert_eq!(chat.lineage_of("t3").unwrap().unwrap().root, "t1");
    assert_eq!(
        chat.streak("/p", "ann", TrustKind::LargeChange).unwrap(),
        1.0
    );
    numbers.initialize().unwrap();
    assert_eq!(
        numbers
            .get_task_metrics(&MetricsFilter::default())
            .unwrap()
            .len(),
        2
    );
}
