//! A stored review status the code does not know, against what the original reads and writes back.

#![allow(clippy::unwrap_used)]

use std::path::Path;

use sb_contracts::dashboard::workspace_events::goal_tree_to_dag_payload;
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_goals::goals::goal_storage::{GoalStorage, NodeUpdate};
use sb_js::json::Value;
use sb_replay::{Case, Outcome, TempDir, assert_replay, object};
use sb_sqlite::Db;

fn tree() -> GoalTree {
    let mut nodes = GoalNodes::new();
    nodes.set(
        "n1".to_owned(),
        GoalNode {
            id: "n1".to_owned(),
            parent_id: None,
            task: "a task".into(),
            depends_on: Vec::new(),
            depth: 0.0,
            status: GoalStatus::Pending,
            result: None,
            error: None,
            created_at: 1.0,
            updated_at: 2.0,
            started_at: None,
            completed_at: None,
            retry_count: None,
            redecomposition_count: None,
            review_status: None,
            review_iterations: None,
        },
    );
    GoalTree {
        root_id: "r1".to_owned(),
        session_id: "s1".to_owned(),
        task_description: "t".into(),
        nodes,
        created_at: 1.0,
        plan_summary: None,
    }
}

fn run(case: &Case) -> Outcome {
    let dir = TempDir::new().unwrap();
    let path = Path::new(&dir.path()).join("goals.db");
    let path = path.to_string_lossy().into_owned();
    let db = Db::spawn().unwrap();
    let mut storage = GoalStorage::new(db.clone(), path.clone()).with_strada_home(dir.path());
    storage.initialize().unwrap();
    storage.upsert_tree(&tree(), None).unwrap();

    let raw = db.open(&path).unwrap();
    let stored = case
        .input
        .as_object()
        .unwrap()
        .get("stored")
        .unwrap()
        .clone();
    db.with(&raw, move |c| {
        sb_sqlite::run(c, "UPDATE goal_nodes SET review_status = ?", &[stored])
    })
    .unwrap();
    let stored_as = || {
        db.with(&raw, |c| {
            sb_sqlite::get(
                c,
                "SELECT typeof(review_status) AS type, review_status AS value FROM goal_nodes",
                &[],
            )
        })
        .unwrap()
        .map_or(Value::Null, Value::Object)
    };

    let read_tree = storage.get_tree("r1").unwrap().unwrap();
    let node = read_tree.nodes.get("n1").unwrap();
    let read = node.review_status.as_ref().map(|s| s.as_str().to_owned());
    let dag = goal_tree_to_dag_payload(&read_tree, None).nodes[0]
        .review_status
        .clone();
    storage.upsert_tree(&read_tree, None).unwrap();
    let saved = stored_as();
    storage
        .update_node_status(
            "n1",
            "failed",
            NodeUpdate {
                retry_count: Some(0.0),
                redecomposition_count: Some(0.0),
                review_status: read.as_deref().map(Into::into),
                review_iterations: Some(0.0),
                ..NodeUpdate::default()
            },
        )
        .unwrap();
    let updated = stored_as();
    Outcome::Ok(object([
        ("read", read.map_or(Value::Null, |r| r.as_str().into())),
        ("dag", dag.as_str().into()),
        ("saved", saved),
        ("updated", updated),
    ]))
}

#[test]
fn a_status_the_code_does_not_know_is_read_and_saved_as_it_stands() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-goals/W12-DATA1/review.json");
    assert_replay(&fixture, run);
}
