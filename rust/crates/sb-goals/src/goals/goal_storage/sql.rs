//! The schema and the statements of `goals/goal-storage.ts`, text for text.

pub(super) const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS goal_trees (
  root_id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL,
  task_description TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'pending',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  plan_summary TEXT
);

CREATE TABLE IF NOT EXISTS goal_nodes (
  id TEXT PRIMARY KEY,
  root_id TEXT NOT NULL,
  parent_id TEXT,
  task TEXT NOT NULL,
  depends_on TEXT NOT NULL DEFAULT '[]',
  depth INTEGER NOT NULL DEFAULT 0,
  status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN ('pending','executing','completed','failed','skipped')),
  result TEXT,
  error TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  started_at INTEGER,
  completed_at INTEGER,
  retry_count INTEGER NOT NULL DEFAULT 0,
  redecomposition_count INTEGER NOT NULL DEFAULT 0,
  review_status TEXT DEFAULT 'none',
  review_iterations INTEGER DEFAULT 0,
  FOREIGN KEY (root_id) REFERENCES goal_trees(root_id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_goal_nodes_root ON goal_nodes(root_id);
CREATE INDEX IF NOT EXISTS idx_goal_nodes_status ON goal_nodes(root_id, status);
CREATE INDEX IF NOT EXISTS idx_goal_trees_session ON goal_trees(session_id);
CREATE INDEX IF NOT EXISTS idx_goal_trees_status ON goal_trees(status);
"#;

/// A statement the store prepares when it is initialized, under its name in the original.
#[derive(Clone, Copy)]
pub(super) struct Statement {
    pub name: &'static str,
    pub sql: &'static str,
}

/// Only prepared: its one user, `saveTree`, is left out. A table without one of its columns fails
/// here first.
const INSERT_TREE: Statement = Statement {
    name: "insertTree",
    sql: r#"
        INSERT INTO goal_trees (root_id, session_id, task_description, status, created_at, updated_at, plan_summary)
        VALUES (?, ?, ?, ?, ?, ?, ?)
      "#,
};

/// Only prepared, as [`INSERT_TREE`].
const INSERT_NODE: Statement = Statement {
    name: "insertNode",
    sql: r#"
        INSERT INTO goal_nodes (id, root_id, parent_id, task, depends_on, depth, status, result, error, created_at, updated_at, started_at, completed_at, retry_count, redecomposition_count, review_status, review_iterations)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      "#,
};

pub(super) const GET_TREE: Statement = Statement {
    name: "getTree",
    sql: r#"SELECT * FROM goal_trees WHERE root_id = ?"#,
};

pub(super) const GET_NODES_BY_ROOT: Statement = Statement {
    name: "getNodesByRoot",
    sql: r#"SELECT * FROM goal_nodes WHERE root_id = ?"#,
};

pub(super) const UPDATE_NODE_STATUS: Statement = Statement {
    name: "updateNodeStatus",
    sql: r#"
        UPDATE goal_nodes SET status = ?, result = ?, error = ?, updated_at = ?, retry_count = ?, redecomposition_count = ?, review_status = ?, review_iterations = ? WHERE id = ?
      "#,
};

pub(super) const GET_TREES_BY_SESSION: Statement = Statement {
    name: "getTreesBySession",
    sql: r#"SELECT * FROM goal_trees WHERE session_id = ? ORDER BY created_at DESC LIMIT 50"#,
};

pub(super) const DELETE_TREE: Statement = Statement {
    name: "deleteTree",
    sql: r#"DELETE FROM goal_trees WHERE root_id = ?"#,
};

pub(super) const UPSERT_TREE: Statement = Statement {
    name: "upsertTree",
    sql: r#"
        INSERT INTO goal_trees (root_id, session_id, task_description, status, created_at, updated_at, plan_summary)
        VALUES (?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(root_id) DO UPDATE SET
          session_id = excluded.session_id,
          task_description = excluded.task_description,
          status = excluded.status,
          created_at = excluded.created_at,
          updated_at = excluded.updated_at,
          plan_summary = excluded.plan_summary
      "#,
};

pub(super) const UPSERT_NODE: Statement = Statement {
    name: "upsertNode",
    sql: r#"
        INSERT OR REPLACE INTO goal_nodes (id, root_id, parent_id, task, depends_on, depth, status, result, error, created_at, updated_at, started_at, completed_at, retry_count, redecomposition_count, review_status, review_iterations)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      "#,
};

pub(super) const DELETE_NODES_BY_ROOT: Statement = Statement {
    name: "deleteNodesByRoot",
    sql: r#"DELETE FROM goal_nodes WHERE root_id = ?"#,
};

pub(super) const GET_INTERRUPTED_TREES: Statement = Statement {
    name: "getInterruptedTrees",
    sql: r#"SELECT * FROM goal_trees WHERE status = 'executing' ORDER BY updated_at DESC LIMIT 20"#,
};

pub(super) const UPDATE_TREE_STATUS: Statement = Statement {
    name: "updateTreeStatus",
    sql: r#"UPDATE goal_trees SET status = ?, updated_at = ? WHERE root_id = ?"#,
};

pub(super) const PRUNE_OLD_TREES: Statement = Statement {
    name: "pruneOldTrees",
    sql: r#"DELETE FROM goal_trees WHERE status IN ('completed', 'failed', 'blocked') AND updated_at <= ?"#,
};

pub(super) const SET_NODE_STARTED_AT: Statement = Statement {
    name: "setNodeStartedAt",
    sql: r#"UPDATE goal_nodes SET started_at = ? WHERE id = ? AND started_at IS NULL"#,
};

pub(super) const SET_NODE_COMPLETED_AT: Statement = Statement {
    name: "setNodeCompletedAt",
    sql: r#"UPDATE goal_nodes SET completed_at = ? WHERE id = ?"#,
};

/// In the order the original prepares them.
pub(super) const PREPARED: [Statement; 15] = [
    INSERT_TREE,
    INSERT_NODE,
    GET_TREE,
    GET_NODES_BY_ROOT,
    UPDATE_NODE_STATUS,
    GET_TREES_BY_SESSION,
    DELETE_TREE,
    UPSERT_TREE,
    UPSERT_NODE,
    DELETE_NODES_BY_ROOT,
    GET_INTERRUPTED_TREES,
    UPDATE_TREE_STATUS,
    PRUNE_OLD_TREES,
    SET_NODE_STARTED_AT,
    SET_NODE_COMPLETED_AT,
];

pub(super) const STALE_ACTIVE_TREES: &str = r#"
      SELECT t.root_id FROM goal_trees t
      WHERE t.status IN ('executing', 'paused') AND t.updated_at <= ?
        AND NOT EXISTS (SELECT 1 FROM goal_nodes n WHERE n.root_id = t.root_id AND n.updated_at > ?)
    "#;
pub(super) const REMOVE_TREE: &str = "DELETE FROM goal_trees WHERE root_id = ?";
