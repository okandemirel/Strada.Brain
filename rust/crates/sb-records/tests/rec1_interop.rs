//! Both processes on one file: what the port writes, the original reads and writes on, and the
//! port reads that back.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::rc::Rc;

use common::{TempDir, fixture};
use sb_contracts::config::subsystem_config_types::UrgencyLevel;
use sb_contracts::daemon::daemon_types::{ApprovalEntry, ApprovalStatus};
use sb_contracts::daemon::reporting::notification_types::TriggerFireResult;
use sb_js::json::{self, Object, Value};
use sb_records::daemon::daemon_storage::*;
use sb_records::history::project_history::{ReadProjectHistoryQuery, get_project_history_store};
use sb_records::identity::identity_state::IdentityStateManager;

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
        .arg(fixture("W4-REC1/driver.ts"))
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

fn at<'a>(value: &'a Value, path: &[&str]) -> &'a Value {
    path.iter().fold(value, |value, key| {
        value
            .get(key)
            .unwrap_or_else(|| panic!("no {key} in {value:?}"))
    })
}

fn rows(value: &Value) -> &[Value] {
    value.as_array().unwrap()
}

#[test]
fn node_reads_what_the_port_wrote_and_the_port_reads_it_back() {
    let dir = TempDir::new();
    let daemon_file = dir.join("data/daemon.db");
    let identity_file = dir.join("data/identity.db");
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = Rc::new(
        DaemonStorage::new(db.clone(), daemon_file.clone()).with_strada_home(dir.join("home")),
    );
    storage.initialize().unwrap();
    storage.migrate_agent_budget().unwrap();
    storage.migrate_budget_source().unwrap();
    storage
        .insert_budget_entry_with_source(&SourcedBudgetEntry {
            cost_usd: 1.5,
            timestamp: 7.0,
            source: "daemon".to_owned(),
            agent_id: Some("a".to_owned()),
            task_id: Some("t1".to_owned()),
            ..SourcedBudgetEntry::default()
        })
        .unwrap();
    storage
        .upsert_budget_reservation(&BudgetReservationUpsert {
            id: "r".to_owned(),
            source: "chat".to_owned(),
            estimate_usd: 2.0,
            owner_pid: 5.0,
            created_at: 3.0,
            ..BudgetReservationUpsert::default()
        })
        .unwrap();
    storage
        .touch_budget_owner(5.0, "gen", 3.0, Some("h"))
        .unwrap();
    let mut params = Object::new();
    params.insert("path", "ü/𝔘");
    params.insert("n", 0.1);
    storage
        .insert_approval(&ApprovalEntry {
            id: "a1".to_owned(),
            tool_name: "write".to_owned(),
            params,
            trigger_name: None,
            status: ApprovalStatus::Pending,
            created_at: 1.0,
            decided_at: None,
            decided_by: None,
            expires_at: 2.0,
        })
        .unwrap();
    storage
        .insert_notification_buffer(&BufferInsert {
            urgency: UrgencyLevel::Low,
            title: "t".into(),
            message: "m".into(),
            action_hint: None,
            source_event: Some("e".to_owned()),
            created_at: 4.0,
            chat_id: Some("c".to_owned()),
            channel_type: None,
        })
        .unwrap();
    storage
        .insert_notification_history(&NotificationInsert {
            urgency: UrgencyLevel::High,
            title: "t".into(),
            message: "m".into(),
            delivered_to: vec!["chat".to_owned()],
            created_at: 5.0,
        })
        .unwrap();
    storage
        .insert_trigger_fire_history(&TriggerFireInsert {
            trigger_name: "n".to_owned(),
            result: TriggerFireResult::Success,
            duration_ms: Some(12.0),
            task_id: None,
            timestamp: 6.0,
        })
        .unwrap();
    storage.set_daemon_state("k", "v").unwrap();
    let history = get_project_history_store(&storage);
    let mut owner = Object::new();
    owner.insert("scope", "user");
    owner.insert("userId", "ann");
    let mut input = Object::new();
    input.insert("kind", "decision");
    input.insert("projectId", "P");
    input.insert("summary", "by the port");
    input.insert("owner", owner);
    let recorded = history.record(&Value::Object(input)).unwrap();
    let mut identity = IdentityStateManager::new(db.clone(), identity_file.clone(), None)
        .with_strada_home(dir.join("home"));
    identity.initialize().unwrap();
    identity.record_boot().unwrap();
    identity.increment_messages();
    identity.close().unwrap();
    storage.close().unwrap();

    let request = json::stringify(&Value::Array(vec![
        daemon_file.as_str().into(),
        identity_file.as_str().into(),
    ]))
    .unwrap();
    let reply = node(&dir, &request);
    let read = at(&reply, &["ok", "read"]);
    assert_eq!(at(read, &["spend"]).as_number(), Some(1.5));
    assert_eq!(at(read, &["task", "entries"]).as_number(), Some(1.0));
    assert_eq!(rows(at(read, &["reservations"])).len(), 1);
    assert_eq!(rows(at(read, &["owners"])).len(), 1);
    let approval = &rows(at(read, &["approvals"]))[0];
    assert_eq!(
        json::stringify(at(approval, &["params"])).unwrap(),
        r#"{"path":"ü/𝔘","n":0.1}"#
    );
    assert_eq!(rows(at(read, &["buffered"])).len(), 1);
    assert_eq!(rows(at(read, &["notified"])).len(), 1);
    assert_eq!(rows(at(read, &["fired"])).len(), 1);
    assert_eq!(
        at(read, &["state"]).as_str().unwrap().to_string_lossy(),
        "v"
    );
    assert_eq!(
        json::stringify(&rows(at(read, &["history"]))[0]).unwrap(),
        json::stringify(&recorded.to_value()).unwrap()
    );
    assert_eq!(at(read, &["identity", "bootCount"]).as_number(), Some(1.0));
    assert_eq!(
        at(read, &["identity", "totalMessages"]).as_number(),
        Some(1.0)
    );
    assert_eq!(
        at(read, &["identity", "cleanShutdown"]).as_bool(),
        Some(false)
    );

    // What Node wrote into the same files.
    storage.initialize().unwrap();
    storage.migrate_budget_source().unwrap();
    assert_eq!(storage.sum_budget_for_task("t1").unwrap().total_usd, 5.5);
    assert_eq!(storage.list_budget_owners().unwrap().len(), 2);
    let listed = get_project_history_store(&storage)
        .list(&ReadProjectHistoryQuery {
            viewer: Some("ann".to_owned()),
            ..ReadProjectHistoryQuery::default()
        })
        .unwrap();
    assert_eq!(listed.len(), 2);
    let mut identity =
        IdentityStateManager::new(db, identity_file, None).with_strada_home(dir.join("home"));
    identity.initialize().unwrap();
    assert_eq!(identity.get_state().boot_count, 2.0);
    assert!(identity.get_state().clean_shutdown);
}
