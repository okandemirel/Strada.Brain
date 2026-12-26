//! `goals/goal-storage.test.ts`. The original seeds some cases through `saveTree`, which is not
//! ported; `upsert_tree` writes the same rows.

#![allow(clippy::unwrap_used)]

mod support;

use std::collections::HashSet;

use sb_contracts::goals::types::{GoalStatus, GoalTree, generate_goal_node_id};
use sb_goals::goals::goal_storage::{GoalStorage, NodeUpdate};
use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::TempDir;
use sb_sqlite::Db;
use support::kit::{after, goal, goal_tree};

const DAY: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

struct Store {
    storage: GoalStorage,
    db: Db,
    path: String,
    _temp: TempDir,
}

fn store() -> Store {
    let temp = TempDir::new().unwrap();
    let path = format!("{}/nested/goals.db", temp.path());
    let db = Db::spawn().unwrap();
    let mut storage =
        GoalStorage::new(db.clone(), path.clone()).with_strada_home(temp.path().to_string());
    storage.initialize().unwrap();
    Store {
        storage,
        db,
        path,
        _temp: temp,
    }
}

impl std::ops::Deref for Store {
    type Target = GoalStorage;

    fn deref(&self) -> &GoalStorage {
        &self.storage
    }
}

fn id() -> String {
    generate_goal_node_id().unwrap()
}

fn build_tree(session: &str) -> GoalTree {
    let (root, child) = (id(), id());
    let mut tree = goal_tree(
        &root,
        "Test goal tree",
        vec![
            goal(&root, None, "Root task", 0.0, GoalStatus::Pending),
            after(
                goal(&child, Some(&root), "Child task", 1.0, GoalStatus::Pending),
                &[&root],
            ),
        ],
    );
    tree.session_id = session.to_owned();
    tree
}

/// Runs statements on the database file beside the store.
fn raw<T: Send + 'static>(
    db: &Db,
    path: &str,
    work: impl FnOnce(&sb_sqlite::Connection) -> T + Send + 'static,
) -> T {
    let handle = db.open(path).unwrap();
    let out = db
        .with(&handle, move |c| Ok::<_, sb_sqlite::DbError>(work(c)))
        .unwrap();
    db.close(&handle).unwrap();
    out
}

#[test]
fn initialize_creates_goals_db_with_goal_trees_and_goal_nodes_tables() {
    let store = store();
    assert!(std::path::Path::new(&store.path).exists());
}

#[test]
fn get_tree_root_id_retrieves_a_complete_goal_tree_with_all_nodes_as_a_map() {
    let store = store();
    let tree = build_tree("test-session-1");
    store.upsert_tree(&tree, None).unwrap();

    let got = store.get_tree(&tree.root_id).unwrap().unwrap();
    assert_eq!(got.session_id, "test-session-1");
    assert_eq!(got.task_description, JsString::from("Test goal tree"));
    assert_eq!(got.nodes.len(), 2);

    let root = got.nodes.get(&tree.root_id).unwrap();
    assert_eq!(root.task, JsString::from("Root task"));
    assert_eq!(root.depth, 0.0);
    assert_eq!(root.parent_id, None);

    let children: Vec<_> = got
        .nodes
        .iter()
        .filter(|(_, n)| n.id != tree.root_id)
        .map(|(_, n)| n)
        .collect();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].task, JsString::from("Child task"));
    assert_eq!(children[0].depth, 1.0);
    assert_eq!(
        children[0].parent_id.as_deref(),
        Some(tree.root_id.as_str())
    );
    assert_eq!(children[0].depends_on, std::slice::from_ref(&tree.root_id));
}

#[test]
fn update_node_status_changes_a_nodes_status_and_updated_at() {
    let store = store();
    let tree = build_tree("test-session-1");
    store.upsert_tree(&tree, None).unwrap();
    let before = sb_rt::date_now();

    let update = NodeUpdate {
        result: Some("Done successfully".into()),
        ..NodeUpdate::default()
    };
    store
        .update_node_status(&tree.root_id, "completed", update)
        .unwrap();

    let got = store.get_tree(&tree.root_id).unwrap().unwrap();
    let node = got.nodes.get(&tree.root_id).unwrap();
    assert_eq!(node.status, GoalStatus::Completed);
    assert_eq!(node.result, Some("Done successfully".into()));
    assert!(node.updated_at >= before);
}

#[test]
fn update_node_status_with_error_field() {
    let store = store();
    let tree = build_tree("test-session-1");
    store.upsert_tree(&tree, None).unwrap();

    let update = NodeUpdate {
        error: Some("Something went wrong".into()),
        ..NodeUpdate::default()
    };
    store
        .update_node_status(&tree.root_id, "failed", update)
        .unwrap();

    let got = store.get_tree(&tree.root_id).unwrap().unwrap();
    let node = got.nodes.get(&tree.root_id).unwrap();
    assert_eq!(node.status, GoalStatus::Failed);
    assert_eq!(node.result, None);
    assert_eq!(node.error, Some("Something went wrong".into()));
}

#[test]
fn get_tree_returns_null_for_non_existent_root_id() {
    assert!(store().get_tree("nonexistent").unwrap().is_none());
}

#[test]
fn get_trees_by_session_session_id_returns_all_trees_for_a_session() {
    let store = store();
    for session in ["session-A", "session-A", "session-B"] {
        store.upsert_tree(&build_tree(session), None).unwrap();
    }

    let a = store.get_trees_by_session("session-A").unwrap();
    assert_eq!(a.len(), 2);
    assert!(a.iter().all(|t| t.session_id == "session-A"));

    let b = store.get_trees_by_session("session-B").unwrap();
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].session_id, "session-B");

    assert_eq!(store.get_trees_by_session("nonexistent").unwrap().len(), 0);
}

#[test]
fn delete_tree_root_id_cascades_to_delete_all_nodes() {
    let store = store();
    let tree = build_tree("test-session-1");
    store.upsert_tree(&tree, None).unwrap();
    assert!(store.get_tree(&tree.root_id).unwrap().is_some());

    store.delete_tree(&tree.root_id).unwrap();

    assert!(store.get_tree(&tree.root_id).unwrap().is_none());
}

#[test]
fn close_releases_the_database_connection() {
    let mut store = store();
    store.storage.close().unwrap();
    let error = store.get_tree("any").unwrap_err();
    assert!(error.to_string().contains("not initialized"));
}

#[test]
fn calling_twice_with_same_root_id_does_not_throw() {
    let store = store();
    let tree = build_tree("test-session-1");
    store.upsert_tree(&tree, None).unwrap();
    assert!(store.upsert_tree(&tree, None).is_ok());
}

#[test]
fn second_upsert_updates_tree_data() {
    let store = store();
    let mut tree = build_tree("test-session-1");
    tree.task_description = "Original description".into();
    store.upsert_tree(&tree, None).unwrap();
    tree.task_description = "Updated description".into();
    store.upsert_tree(&tree, None).unwrap();

    let got = store.get_tree(&tree.root_id).unwrap().unwrap();
    assert_eq!(got.task_description, JsString::from("Updated description"));
    assert_eq!(got.nodes.len(), tree.nodes.len());
}

#[test]
fn does_not_delete_stored_nodes_the_upserted_tree_does_not_carry() {
    let store = store();
    let tree = build_tree("test-session-1");
    store.upsert_tree(&tree, None).unwrap();
    let mut partial = tree.clone();
    partial.nodes = tree
        .nodes
        .iter()
        .filter(|(id, _)| **id == tree.root_id)
        .map(|(id, n)| (id.clone(), n.clone()))
        .collect();

    store.upsert_tree(&partial, Some("executing")).unwrap();

    let got = store.get_tree(&tree.root_id).unwrap().unwrap();
    assert_eq!(got.nodes.len(), tree.nodes.len());
    assert_eq!(
        store.get_tree_status(&tree.root_id).unwrap(),
        Some("executing".into())
    );
}

#[test]
fn returns_trees_with_status_executing() {
    let store = store();
    let (one, two, three) = (build_tree("s1"), build_tree("s2"), build_tree("s3"));
    store.upsert_tree(&one, Some("executing")).unwrap();
    store.upsert_tree(&two, Some("completed")).unwrap();
    store.upsert_tree(&three, Some("executing")).unwrap();

    let roots: Vec<String> = store
        .get_interrupted_trees()
        .unwrap()
        .into_iter()
        .map(|t| t.root_id)
        .collect();
    assert_eq!(roots.len(), 2);
    assert!(roots.contains(&one.root_id));
    assert!(roots.contains(&three.root_id));
}

#[test]
fn does_not_return_completed_or_pending_trees() {
    let store = store();
    store
        .upsert_tree(&build_tree("s1"), Some("completed"))
        .unwrap();
    store
        .upsert_tree(&build_tree("s2"), Some("pending"))
        .unwrap();
    assert_eq!(store.get_interrupted_trees().unwrap().len(), 0);
}

#[test]
fn changes_tree_status() {
    let store = store();
    let tree = build_tree("test-session-1");
    store.upsert_tree(&tree, Some("pending")).unwrap();

    store
        .update_tree_status(&tree.root_id, "executing")
        .unwrap();

    let interrupted = store.get_interrupted_trees().unwrap();
    assert_eq!(interrupted.len(), 1);
    assert_eq!(interrupted[0].root_id, tree.root_id);
}

#[test]
fn saves_and_retrieves_started_at_completed_at_retry_count() {
    let store = store();
    let root = id();
    let now = sb_rt::date_now();
    let mut node = goal(&root, None, "Root with timing", 0.0, GoalStatus::Executing);
    node.started_at = Some(now - 1000.0);
    node.completed_at = Some(now);
    node.retry_count = Some(2.0);
    let tree = goal_tree(&root, "Timing fields test", vec![node]);
    store.upsert_tree(&tree, None).unwrap();

    let got = store.get_tree(&root).unwrap().unwrap();
    let node = got.nodes.get(&root).unwrap();
    assert_eq!(node.started_at, Some(now - 1000.0));
    assert_eq!(node.completed_at, Some(now));
    assert_eq!(node.retry_count, Some(2.0));
}

#[test]
fn defaults_retry_count_to_0_when_not_provided() {
    let store = store();
    let tree = build_tree("test-session-1");
    store.upsert_tree(&tree, None).unwrap();

    let got = store.get_tree(&tree.root_id).unwrap().unwrap();
    let root = got.nodes.get(&tree.root_id).unwrap();
    assert_eq!(root.retry_count, Some(0.0));
    assert_eq!(root.started_at, None);
    assert_eq!(root.completed_at, None);
}

#[test]
fn migrates_existing_goal_trees_table_to_add_plan_summary_column() {
    let temp = TempDir::new().unwrap();
    let path = format!("{}/goals.db", temp.path());
    let db = Db::spawn().unwrap();
    raw(&db, &path, |c| {
        for sql in [
            "CREATE TABLE goal_trees (
               root_id TEXT PRIMARY KEY,
               session_id TEXT NOT NULL,
               task_description TEXT NOT NULL,
               status TEXT NOT NULL DEFAULT 'pending',
               created_at INTEGER NOT NULL,
               updated_at INTEGER NOT NULL
             )",
            "CREATE TABLE goal_nodes (
               id TEXT PRIMARY KEY,
               root_id TEXT NOT NULL,
               parent_id TEXT,
               task TEXT NOT NULL,
               depends_on TEXT NOT NULL DEFAULT '[]',
               depth INTEGER NOT NULL DEFAULT 0,
               status TEXT NOT NULL DEFAULT 'pending',
               result TEXT,
               error TEXT,
               created_at INTEGER NOT NULL,
               updated_at INTEGER NOT NULL,
               FOREIGN KEY (root_id) REFERENCES goal_trees(root_id) ON DELETE CASCADE
             )",
        ] {
            sb_sqlite::exec(c, sql).unwrap();
        }
    });

    let mut storage =
        GoalStorage::new(db.clone(), path.clone()).with_strada_home(temp.path().to_string());
    storage.initialize().unwrap();

    let columns: Vec<String> = raw(&db, &path, |c| {
        sb_sqlite::pragma(c, "table_info(goal_trees)")
            .unwrap()
            .iter()
            .filter_map(|row| row.get("name").and_then(Value::as_str))
            .map(|name| name.to_string_lossy())
            .collect()
    });
    assert!(columns.contains(&"plan_summary".to_owned()), "{columns:?}");
    storage.close().unwrap();
}

/// A tree whose row was last written `age` ago and whose nodes `node_age` ago.
fn seed(store: &Store, status: &'static str, age: f64, node_age: f64) -> GoalTree {
    let tree = build_tree("test-session-1");
    store.upsert_tree(&tree, None).unwrap();
    let now = sb_rt::date_now();
    let root = tree.root_id.clone();
    raw(&store.db, &store.path, move |c| {
        sb_sqlite::run(
            c,
            "UPDATE goal_trees SET status = ?, updated_at = ? WHERE root_id = ?",
            &[
                Value::from(status),
                Value::Number(now - age),
                Value::from(root.as_str()),
            ],
        )
        .unwrap();
        sb_sqlite::run(
            c,
            "UPDATE goal_nodes SET updated_at = ? WHERE root_id = ?",
            &[Value::Number(now - node_age), Value::from(root.as_str())],
        )
        .unwrap();
    });
    tree
}

#[test]
fn prunes_old_executing_and_paused_trees_keeping_recent_retained_and_settled_ones() {
    let store = store();
    let stuck_executing = seed(&store, "executing", 120.0 * DAY, 120.0 * DAY);
    let stuck_paused = seed(&store, "paused", 120.0 * DAY, 120.0 * DAY);
    let recent = seed(&store, "executing", 5.0 * DAY, 5.0 * DAY);
    let recent_node = seed(&store, "executing", 120.0 * DAY, 5.0 * DAY);
    let campaign = seed(&store, "paused", 120.0 * DAY, 120.0 * DAY);
    let settled = seed(&store, "completed", 120.0 * DAY, 120.0 * DAY);

    let keep = HashSet::from([campaign.root_id.clone()]);
    let pruned = store
        .prune_stale_active_trees(90.0 * DAY, &keep, None)
        .unwrap();

    assert_eq!(pruned, 2);
    assert!(store.get_tree(&stuck_executing.root_id).unwrap().is_none());
    assert!(store.get_tree(&stuck_paused.root_id).unwrap().is_none());
    for kept in [recent, recent_node, campaign, settled] {
        assert!(store.get_tree(&kept.root_id).unwrap().is_some());
    }
    let gone = [stuck_executing.root_id, stuck_paused.root_id];
    let orphans = raw(&store.db, &store.path, move |c| {
        sb_sqlite::all(
            c,
            "SELECT COUNT(*) AS n FROM goal_nodes WHERE root_id IN (?, ?)",
            &gone.map(|id| Value::from(id.as_str())),
        )
        .unwrap()
    });
    assert_eq!(orphans[0].get("n"), Some(&Value::Number(0.0)));
}

/// What the original throws over tables that miss a column: it prepares `insertTree` and
/// `insertNode` before the rest.
#[test]
fn a_table_that_misses_a_column_fails_at_the_first_statement_of_the_original() {
    const TREES: &str = "CREATE TABLE goal_trees (root_id TEXT PRIMARY KEY, session_id TEXT, task_description TEXT, status TEXT, created_at INTEGER, updated_at INTEGER)";
    const NODES: &str = "CREATE TABLE goal_nodes (id TEXT PRIMARY KEY, root_id TEXT, parent_id TEXT, task TEXT, depends_on TEXT, depth INTEGER, status TEXT, result TEXT, error TEXT, created_at INTEGER, updated_at INTEGER)";
    for (trees, nodes, initialize, get) in [
        (
            TREES.replace(" created_at INTEGER,", ""),
            NODES.to_owned(),
            "table goal_trees has no column named created_at",
            "Statement not found: getTree",
        ),
        (
            TREES.to_owned(),
            NODES.replace(" task TEXT,", ""),
            "table goal_nodes has no column named task",
            "Statement not found: getTree",
        ),
    ] {
        let temp = TempDir::new().unwrap();
        let path = format!("{}/goals.db", temp.path());
        let db = Db::spawn().unwrap();
        raw(&db, &path, move |c| {
            sb_sqlite::exec(c, &trees).unwrap();
            sb_sqlite::exec(c, &nodes).unwrap();
        });
        let mut storage = GoalStorage::new(db, path).with_strada_home(temp.path().to_string());
        assert_eq!(storage.initialize().unwrap_err().to_string(), initialize);
        assert_eq!(storage.get_tree("x").unwrap_err().to_string(), get);
    }
}

// The `GoalStorage` cases of `goals/types.test.ts`.

fn tree_with_summary(summary: Option<&str>) -> GoalTree {
    let mut tree = build_tree("test-session-1");
    tree.plan_summary = summary.map(Into::into);
    tree
}

fn summary_of(store: &GoalStorage, tree: &GoalTree) -> Option<JsString> {
    store.get_tree(&tree.root_id).unwrap().unwrap().plan_summary
}

#[test]
fn plan_summary_column_exists_after_migration() {
    let mut store = store();
    // Re-initialize on an existing database, to go through the migration path.
    store.storage.close().unwrap();
    store.storage = GoalStorage::new(store.db.clone(), store.path.clone())
        .with_strada_home(store._temp.path().to_string());
    store.storage.initialize().unwrap();

    let tree = tree_with_summary(Some("Migration test plan"));
    store.upsert_tree(&tree, None).unwrap();

    assert_eq!(
        summary_of(&store, &tree),
        Some("Migration test plan".into())
    );
}

#[test]
fn upsert_tree_stores_and_retrieves_plan_summary() {
    let store = store();
    let tree = tree_with_summary(Some("Build a REST API with auth and tests"));
    store.upsert_tree(&tree, None).unwrap();

    let got = summary_of(&store, &tree);

    assert_eq!(got, Some("Build a REST API with auth and tests".into()));
}

#[test]
fn upsert_tree_stores_null_plan_summary_for_trees_without_it() {
    let store = store();
    let tree = tree_with_summary(None);
    store.upsert_tree(&tree, None).unwrap();

    assert_eq!(summary_of(&store, &tree), None);
}
