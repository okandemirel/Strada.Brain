//! `memory/unified/task-execution-store.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_memory::memory::unified::task_execution_store::{
    TaskExecutionMemory, TaskExecutionSnapshot, TaskExecutionStore,
};
use sb_sqlite::{Db, Handle};

fn open() -> (Db, Handle, TaskExecutionStore) {
    let db = Db::spawn().unwrap();
    let handle = db.open(":memory:").unwrap();
    let store = TaskExecutionStore::new(db.clone(), handle.clone()).unwrap();
    (db, handle, store)
}

fn list(items: &[&str]) -> Vec<JsString> {
    items.iter().map(|i| JsString::from(*i)).collect()
}

fn json_list(value: &Value) -> String {
    json::stringify(value).unwrap()
}

fn memory(store: &TaskExecutionStore, key: &str) -> TaskExecutionMemory {
    store.get_memory(key).unwrap().unwrap()
}

#[test]
fn stores_session_summaries_separately_from_execution_recovery_state() {
    let (_db, _handle, store) = open();
    store
        .update_session_summary(
            "user-1",
            "Investigated the Unity level import failure.",
            &list(&["Compare asset YAML against runtime state"]),
            &list(&["unity", "levels"]),
        )
        .unwrap();
    let m = memory(&store, "user-1");
    assert!(
        m.session_summary
            .unwrap()
            .contains("Unity level import failure")
    );
    assert_eq!(
        json_list(&m.open_items),
        r#"["Compare asset YAML against runtime state"]"#
    );
    assert_eq!(json_list(&m.topics), r#"["unity","levels"]"#);
    assert_eq!(m.branch_summary, None);
}

#[test]
fn merges_execution_snapshots_without_overwriting_session_summaries() {
    let (_db, _handle, store) = open();
    store
        .update_session_summary(
            "user-2",
            "Recent session summary",
            &list(&["Replay the failing editor path"]),
            &list(&["unity"]),
        )
        .unwrap();
    store
        .update_execution_snapshot(
            "user-2",
            &TaskExecutionSnapshot {
                branch_summary: Some(
                    "Branch branch-2 | stable checkpoint: inspected Level_031".to_owned(),
                ),
                verifier_summary: Some(
                    "Verifier requires reproducing the live Unity failure path.".to_owned(),
                ),
                learned_insights: Some(list(&[
                    "Avoid assuming serialized YAML is enough without runtime confirmation.",
                ])),
            },
        )
        .unwrap();
    let m = memory(&store, "user-2");
    assert_eq!(m.session_summary.as_deref(), Some("Recent session summary"));
    assert!(m.branch_summary.unwrap().contains("branch-2"));
    assert!(
        m.verifier_summary
            .unwrap()
            .contains("live Unity failure path")
    );
    assert_eq!(
        json_list(&m.learned_insights),
        r#"["Avoid assuming serialized YAML is enough without runtime confirmation."]"#
    );
}

#[test]
fn stores_summaries_and_snapshots_with_secrets_redacted_mem_21() {
    let (db, handle, store) = open();
    let token = format!("{}{}", "ghp_", "abcdefghijklmnopqrstuvwxyz123456");
    store
        .update_session_summary(
            "user-1",
            &format!("User pasted {token} while configuring the CI upload."),
            &[format!("Rotate {token}").into()],
            &list(&["ci"]),
        )
        .unwrap();
    store
        .update_execution_snapshot(
            "user-1",
            &TaskExecutionSnapshot {
                branch_summary: Some(format!("pushed with {token}")),
                verifier_summary: Some(format!("verified {token}")),
                learned_insights: Some(vec![format!("never commit {token}").into()]),
            },
        )
        .unwrap();
    let row = db
        .with(&handle, |c| {
            sb_sqlite::get(
                c,
                "SELECT * FROM task_execution_memory WHERE scope_key = ?",
                &[Value::from("user-1")],
            )
        })
        .unwrap()
        .unwrap();
    assert!(!json_list(&Value::Object(row)).contains(&token));
    let m = memory(&store, "user-1");
    assert!(
        m.session_summary
            .unwrap()
            .contains("while configuring the CI upload")
    );
    assert!(json_list(&m.open_items).contains("Rotate"));
}
