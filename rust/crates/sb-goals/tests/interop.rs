//! `goals.db` between Node and the port, both ways (`fixtures/sb-goals/W6-GOAL/driver.ts`):
//! trees with several nodes, dependencies, failed and interrupted ones and a node update. Needs
//! `node` and the repository's `node_modules`.

#![allow(clippy::unwrap_used)]

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use sb_contracts::goals::types::{GoalNode, GoalStatus, GoalTree};
use sb_goals::goals::goal_storage::{GoalStorage, NodeUpdate};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_replay::TempDir;
use sb_sqlite::Db;
use support::kit::{after, goal, goal_tree};

const SESSIONS: [&str; 3] = ["profile-a", "profile-b", "nobody"];

fn repository() -> PathBuf {
    sb_log::node_fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")).unwrap()
}

/// `node driver.ts <args>` with tsx, a throwaway home and no network.
fn node(home: &str, args: &[&str]) -> Value {
    let repository = repository();
    let sandbox = repository.join("rust/crates/sb-replay/node/sandbox.mjs");
    let output = Command::new("node")
        .args(["--import", "tsx", "--import"])
        .arg(format!("file://{}", sandbox.to_str().unwrap()))
        .arg(repository.join("rust/fixtures/sb-goals/W6-GOAL/driver.ts"))
        .args(args)
        .current_dir(&repository)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        // Node does not start without SystemRoot on Windows.
        .envs(std::env::var_os("SystemRoot").map(|root| ("SystemRoot", root)))
        .env("HOME", home)
        .env("STRADA_HOME", format!("{home}/.strada"))
        .env("TMPDIR", home)
        .env("TSX_DISABLE_CACHE", "1")
        .env("TZ", "UTC")
        .output()
        .expect("node is needed to run the original beside the port");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    json::parse(&String::from_utf8(output.stdout).unwrap()).unwrap()
}

/// A node as `JSON.stringify` writes the original's: an absent value has no key.
fn node_value(node: &GoalNode) -> Value {
    let mut out = Object::new();
    let mut set = |key: &str, value: Value| {
        out.insert(key, value);
    };
    let text = |s: &JsString| Value::String(s.clone());
    set("id", Value::from(node.id.as_str()));
    set(
        "parentId",
        node.parent_id.as_deref().map_or(Value::Null, Value::from),
    );
    set("task", text(&node.task));
    let depends: Vec<Value> = node
        .depends_on
        .iter()
        .map(|d| Value::from(d.as_str()))
        .collect();
    set("dependsOn", Value::from(depends));
    set("depth", Value::Number(node.depth));
    set("status", Value::from(node.status.as_str()));
    if let Some(result) = &node.result {
        set("result", text(result));
    }
    if let Some(error) = &node.error {
        set("error", text(error));
    }
    set("createdAt", Value::Number(node.created_at));
    set("updatedAt", Value::Number(node.updated_at));
    for (key, value) in [
        ("startedAt", node.started_at),
        ("completedAt", node.completed_at),
        ("retryCount", node.retry_count),
        ("redecompositionCount", node.redecomposition_count),
    ] {
        if let Some(value) = value {
            set(key, Value::Number(value));
        }
    }
    if let Some(status) = node.review_status {
        set("reviewStatus", Value::from(status.as_str()));
    }
    if let Some(n) = node.review_iterations {
        set("reviewIterations", Value::Number(n));
    }
    Value::Object(out)
}

fn tree_value(tree: &GoalTree) -> Value {
    let mut out = Object::new();
    let mut set = |key: &str, value: Value| {
        out.insert(key, value);
    };
    set("rootId", Value::from(tree.root_id.as_str()));
    set("sessionId", Value::from(tree.session_id.as_str()));
    set(
        "taskDescription",
        Value::String(tree.task_description.clone()),
    );
    let nodes: Vec<Value> = tree.nodes.iter().map(|(_, n)| node_value(n)).collect();
    set("nodes", Value::from(nodes));
    set("createdAt", Value::Number(tree.created_at));
    if let Some(summary) = &tree.plan_summary {
        set("planSummary", Value::String(summary.clone()));
    }
    Value::Object(out)
}

struct Store {
    storage: GoalStorage,
    db: Db,
    path: String,
}

fn open(home: &str, path: &str) -> Store {
    let db = Db::spawn().unwrap();
    let mut storage =
        GoalStorage::new(db.clone(), path.to_owned()).with_strada_home(home.to_owned());
    storage.initialize().unwrap();
    Store {
        storage,
        db,
        path: path.to_owned(),
    }
}

impl Store {
    /// What the port reads, in the driver's shape, and the file's checks.
    fn read(&self) -> Value {
        let list =
            |trees: Vec<GoalTree>| Value::from(trees.iter().map(tree_value).collect::<Vec<_>>());
        let sessions: Vec<Value> = SESSIONS
            .iter()
            .map(|s| list(self.storage.get_trees_by_session(s).unwrap()))
            .collect();
        let handle = self.db.open(&self.path).unwrap();
        let (check, foreign) = self
            .db
            .with(&handle, |c| {
                let check = sb_sqlite::all(c, "PRAGMA integrity_check", &[])?;
                let foreign = sb_sqlite::all(c, "PRAGMA foreign_key_check", &[])?;
                Ok((check, foreign))
            })
            .unwrap();
        let mut out = Object::new();
        out.insert("sessions", Value::from(sessions));
        out.insert(
            "interrupted",
            list(self.storage.get_interrupted_trees().unwrap()),
        );
        out.insert("check", check[0].get("integrity_check").cloned().unwrap());
        out.insert(
            "foreign",
            Value::from(foreign.into_iter().map(Value::Object).collect::<Vec<_>>()),
        );
        Value::Object(out)
    }
}

fn same(ours: &Value, theirs: &Value) {
    assert_eq!(
        json::stringify(ours).unwrap(),
        json::stringify(theirs).unwrap()
    );
}

#[test]
fn the_original_reads_and_updates_what_the_port_wrote() {
    let temp = TempDir::new().unwrap();
    let home = temp.path().to_string();
    let file = format!("{home}/port/goals.db");
    let store = open(&home, &file);

    let mut failed = after(
        goal(
            "p-fail",
            Some("p-root"),
            "Fails — “ünlü” 🎯",
            1.0,
            GoalStatus::Failed,
        ),
        &["p-done"],
    );
    failed.error = Some("it broke".into());
    failed.retry_count = Some(2.0);
    let mut tree = goal_tree(
        "p-root",
        "A tree of the port",
        vec![
            goal("p-root", None, "Root", 0.0, GoalStatus::Executing),
            goal("p-done", Some("p-root"), "Done", 1.0, GoalStatus::Pending),
            failed,
            after(
                goal("p-run", Some("p-root"), "Running", 1.0, GoalStatus::Pending),
                &["p-done", "p-fail"],
            ),
            after(
                goal("p-wait", Some("p-run"), "Waiting", 2.0, GoalStatus::Pending),
                &["p-run"],
            ),
        ],
    );
    tree.session_id = "profile-a".to_owned();
    tree.plan_summary = Some("the plan".into());
    store.storage.upsert_tree(&tree, Some("executing")).unwrap();
    let mut other = goal_tree(
        "p-other",
        "Another tree",
        vec![goal("p-other", None, "Other", 0.0, GoalStatus::Completed)],
    );
    other.session_id = "profile-b".to_owned();
    store.storage.upsert_tree(&other, None).unwrap();
    let update = NodeUpdate {
        result: Some("done\nwell".into()),
        ..NodeUpdate::default()
    };
    store
        .storage
        .update_node_status("p-done", "completed", update)
        .unwrap();
    store
        .storage
        .update_node_status("p-run", "executing", NodeUpdate::default())
        .unwrap();

    let ours = store.read();
    let text = json::stringify(&ours).unwrap();
    // What was written is what is read, not only the same for both.
    for written in [
        r#""error":"it broke""#,
        r#""retryCount":2"#,
        r#""result":"done\nwell""#,
        r#""dependsOn":["p-done","p-fail"]"#,
        r#""planSummary":"the plan""#,
        r#""task":"Fails — “ünlü” 🎯""#,
    ] {
        assert!(text.contains(written), "{written} is missing: {text}");
    }
    same(&ours, &node(&home, &["read", &file]));

    // Node updates a node; the port reads it back.
    let theirs = node(&home, &["update", &file, "p-wait", "completed", "by node"]);
    let read = store.read();
    same(&read, &theirs);
    assert!(json::stringify(&read).unwrap().contains("by node"));
}

#[test]
fn the_port_reads_and_updates_what_the_original_wrote() {
    let temp = TempDir::new().unwrap();
    let home = temp.path().to_string();
    let file = format!("{home}/node/goals.db");
    let theirs = node(&home, &["write", &file]);
    let store = open(&home, &file);
    let ours = store.read();
    assert!(json::stringify(&ours).unwrap().contains("n-wait"));
    same(&ours, &theirs);
    store
        .storage
        .update_node_status("n-run", "completed", NodeUpdate::default())
        .unwrap();
    same(&store.read(), &node(&home, &["read", &file]));
}
