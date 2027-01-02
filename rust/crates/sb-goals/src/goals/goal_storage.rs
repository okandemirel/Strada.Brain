//! `goals/goal-storage.ts`: goal trees and their nodes in `goals.db`.

mod sql;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree, ReviewStatus};
use sb_js::json::{self, Object, Value};
use sb_js::{JsError, JsString};
use sb_sqlite::{Connection, Db, DbError, Handle, SqliteProfile};

use sql::Statement;

/// What the store throws.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("GoalStorage: resolved dbPath must not contain path traversal")]
    PathTraversal,
    #[error("GoalStorage not initialized. Call initialize() first.")]
    NotInitialized,
    #[error("Statement not found: {0}")]
    StatementNotFound(&'static str),
    #[error(transparent)]
    Db(#[from] DbError),
    /// `JSON.parse` of a row's `depends_on`, or a value `JSON.stringify` cannot write.
    #[error(transparent)]
    Js(#[from] JsError),
}

const COLUMNS_OF_NODES: [(&str, &str); 6] = [
    ("started_at", "INTEGER"),
    ("completed_at", "INTEGER"),
    ("retry_count", "INTEGER NOT NULL DEFAULT 0"),
    ("redecomposition_count", "INTEGER NOT NULL DEFAULT 0"),
    ("review_status", "TEXT DEFAULT 'none'"),
    ("review_iterations", "INTEGER DEFAULT 0"),
];

const COLUMNS_OF_TREES: [(&str, &str); 1] = [("plan_summary", "TEXT")];

/// The arguments of `updateNodeStatus` after the node and its status.
#[derive(Clone, Debug, Default)]
pub struct NodeUpdate {
    pub result: Option<JsString>,
    pub error: Option<JsString>,
    pub retry_count: Option<f64>,
    pub redecomposition_count: Option<f64>,
    pub review_status: Option<JsString>,
    pub review_iterations: Option<f64>,
}

pub struct GoalStorage {
    db: Db,
    db_path: String,
    strada_home: Option<String>,
    connection: Option<Handle>,
    /// The `statements` map of the original: each prepared statement with the connection it was
    /// prepared on.
    statements: HashMap<&'static str, Handle>,
}

/// `database.transaction(work)()` of better-sqlite3, a savepoint inside a transaction.
fn transaction<T>(
    connection: &Connection,
    work: impl FnOnce() -> Result<T, DbError>,
) -> Result<T, DbError> {
    let nested = !connection.is_autocommit();
    let (before, after, undo) = if nested {
        (
            "SAVEPOINT `\t_bs3.\t`",
            "RELEASE `\t_bs3.\t`",
            "ROLLBACK TO `\t_bs3.\t`",
        )
    } else {
        ("BEGIN", "COMMIT", "ROLLBACK")
    };
    sb_sqlite::exec(connection, before)?;
    let outcome = work().and_then(|value| {
        sb_sqlite::exec(connection, after)?;
        Ok(value)
    });
    if outcome.is_err() && !connection.is_autocommit() {
        sb_sqlite::exec(connection, undo)?;
        if nested {
            sb_sqlite::exec(connection, after)?;
        }
    }
    outcome
}

/// Adds the columns a database of an earlier schema lacks.
fn migrate_columns(
    connection: &Connection,
    table: &str,
    columns: &[(&str, &str)],
) -> Result<(), DbError> {
    let existing: HashSet<String> = sb_sqlite::pragma(connection, &format!("table_info({table})"))?
        .iter()
        .filter_map(|row| row.get("name").and_then(Value::as_str))
        .map(|name| name.to_string_lossy())
        .collect();
    for (name, definition) in columns {
        if !existing.contains(*name) {
            sb_sqlite::exec(
                connection,
                &format!("ALTER TABLE {table} ADD COLUMN {name} {definition}"),
            )?;
        }
    }
    Ok(())
}

fn or_null(value: Option<&JsString>) -> Value {
    value.map_or(Value::Null, |v| Value::String(v.clone()))
}

fn number_or_null(value: Option<f64>) -> Value {
    value.map_or(Value::Null, Value::Number)
}

fn text(value: &str) -> Value {
    Value::from(value)
}

/// The parameters of `upsertNode` for one node of a tree.
fn node_params(root_id: &str, node: &GoalNode) -> Result<Vec<Value>, JsError> {
    let depends_on = node.depends_on.iter().map(|d| text(d)).collect::<Vec<_>>();
    Ok(vec![
        text(&node.id),
        text(root_id),
        node.parent_id.as_deref().map_or(Value::Null, text),
        Value::String(node.task.clone()),
        Value::String(json::stringify(&Value::Array(depends_on))?.into()),
        Value::Number(node.depth),
        text(node.status.as_str()),
        or_null(node.result.as_ref()),
        or_null(node.error.as_ref()),
        Value::Number(node.created_at),
        Value::Number(node.updated_at),
        number_or_null(node.started_at),
        number_or_null(node.completed_at),
        Value::Number(node.retry_count.unwrap_or(0.0)),
        Value::Number(node.redecomposition_count.unwrap_or(0.0)),
        text(
            node.review_status
                .as_ref()
                .map_or("none", ReviewStatus::as_str),
        ),
        Value::Number(node.review_iterations.unwrap_or(0.0)),
    ])
}

fn column_text(row: &Object, name: &str) -> Option<JsString> {
    match row.get(name) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

fn column_string(row: &Object, name: &str) -> String {
    column_text(row, name)
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

fn column_number(row: &Object, name: &str) -> Option<f64> {
    match row.get(name) {
        Some(Value::Number(n)) => Some(*n),
        _ => None,
    }
}

fn row_to_node(row: &Object) -> Result<GoalNode, JsError> {
    let depends_on = column_text(row, "depends_on").unwrap_or_default();
    let depends_on = match &json::parse_js(&depends_on)? {
        Value::Array(items) => items
            .iter()
            .filter_map(|item| item.as_str().map(|s| s.to_string_lossy()))
            .collect(),
        _ => Vec::new(),
    };
    Ok(GoalNode {
        id: column_string(row, "id"),
        // An empty parent is no parent.
        parent_id: Some(column_string(row, "parent_id")).filter(|p| !p.is_empty()),
        task: column_text(row, "task").unwrap_or_default(),
        depends_on,
        depth: column_number(row, "depth").unwrap_or_default(),
        // The table's CHECK keeps the column to these five.
        status: GoalStatus::parse(&column_string(row, "status")).unwrap_or(GoalStatus::Pending),
        result: column_text(row, "result"),
        error: column_text(row, "error"),
        created_at: column_number(row, "created_at").unwrap_or_default(),
        updated_at: column_number(row, "updated_at").unwrap_or_default(),
        started_at: column_number(row, "started_at"),
        completed_at: column_number(row, "completed_at"),
        retry_count: Some(column_number(row, "retry_count").unwrap_or(0.0)),
        redecomposition_count: Some(column_number(row, "redecomposition_count").unwrap_or(0.0)),
        review_status: match column_text(row, "review_status") {
            None => Some(ReviewStatus::None),
            Some(status) => Some(ReviewStatus::from_stored(&status.to_string_lossy())),
        },
        review_iterations: Some(column_number(row, "review_iterations").unwrap_or(0.0)),
    })
}

/// A tree row with the node rows of its root.
type RowsOfTree = (Object, Vec<Object>);

fn build_tree((tree, rows): &RowsOfTree) -> Result<GoalTree, JsError> {
    let mut nodes = GoalNodes::new();
    for row in rows {
        let node = row_to_node(row)?;
        nodes.set(node.id.clone(), node);
    }
    Ok(GoalTree {
        root_id: column_string(tree, "root_id"),
        session_id: column_string(tree, "session_id"),
        task_description: column_text(tree, "task_description").unwrap_or_default(),
        nodes,
        created_at: column_number(tree, "created_at").unwrap_or_default(),
        plan_summary: column_text(tree, "plan_summary"),
    })
}

impl GoalStorage {
    pub fn new(db: Db, db_path: impl Into<String>) -> Self {
        GoalStorage {
            db,
            db_path: db_path.into(),
            strada_home: None,
            connection: None,
            statements: HashMap::new(),
        }
    }

    /// Looks for the maintenance lock here and not in the home the environment names.
    pub fn with_strada_home(mut self, home: impl Into<String>) -> Self {
        self.strada_home = Some(home.into());
        self
    }

    /// Opens the database, brings its schema up to date and prepares the statements.
    pub fn initialize(&mut self) -> Result<(), StorageError> {
        let cwd = || {
            std::env::current_dir()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let resolved = sb_js::path::resolve(&[&self.db_path], cwd);
        if resolved.contains("..") {
            return Err(StorageError::PathTraversal);
        }

        let dir = sb_js::path::dirname(&resolved);
        if !dir.is_empty() && dir != "." && !Path::new(&dir).exists() {
            sb_sqlite::make_dirs(&dir)?;
        }

        let connection = self.db.open(&resolved)?;
        self.connection = Some(connection.clone());
        let home = self
            .strada_home
            .clone()
            .unwrap_or_else(sb_sqlite::current_strada_home);
        self.db.with(&connection, move |c| {
            sb_sqlite::configure_sqlite_pragmas(c, &resolved, SqliteProfile::Tasks, &home)?;
            sb_sqlite::exec(c, sql::SCHEMA_SQL)?;
            migrate_columns(c, "goal_nodes", &COLUMNS_OF_NODES)?;
            migrate_columns(c, "goal_trees", &COLUMNS_OF_TREES)
        })?;
        for statement in sql::PREPARED {
            self.db
                .with(&connection, move |c| sb_sqlite::check(c, statement.sql))?;
            self.statements.insert(statement.name, connection.clone());
        }
        Ok(())
    }

    /// Closes the database. Closing twice does nothing.
    pub fn close(&mut self) -> Result<(), StorageError> {
        self.statements.clear();
        match self.connection.take() {
            Some(connection) => Ok(self.db.close(&connection)?),
            None => Ok(()),
        }
    }

    /// [`GoalStorage::close`] for a holder that shares the storage, as the boot does.
    pub fn close_shared(&self) -> Result<(), StorageError> {
        match &self.connection {
            Some(connection) => Ok(self.db.close(connection)?),
            None => Ok(()),
        }
    }

    fn ensure_connection(&self) -> Result<&Handle, StorageError> {
        self.connection.as_ref().ok_or(StorageError::NotInitialized)
    }

    fn statement(&self, statement: Statement) -> Result<&Handle, StorageError> {
        self.statements
            .get(statement.name)
            .ok_or(StorageError::StatementNotFound(statement.name))
    }

    fn all(&self, statement: Statement, params: Vec<Value>) -> Result<Vec<Object>, StorageError> {
        let handle = self.statement(statement)?;
        Ok(self
            .db
            .with(handle, move |c| sb_sqlite::all(c, statement.sql, &params))?)
    }

    fn get_row(
        &self,
        statement: Statement,
        params: Vec<Value>,
    ) -> Result<Option<Object>, StorageError> {
        let handle = self.statement(statement)?;
        Ok(self
            .db
            .with(handle, move |c| sb_sqlite::get(c, statement.sql, &params))?)
    }

    fn run(&self, statement: Statement, params: Vec<Value>) -> Result<usize, StorageError> {
        let handle = self.statement(statement)?;
        Ok(self
            .db
            .with(handle, move |c| sb_sqlite::run(c, statement.sql, &params))?)
    }

    /// The tree-level status, or `None` when the tree is unknown.
    pub fn get_tree_status(&self, root_id: &str) -> Result<Option<JsString>, StorageError> {
        self.ensure_connection()?;
        let row = self.get_row(sql::GET_TREE, vec![text(root_id)])?;
        Ok(row.and_then(|row| column_text(&row, "status")))
    }

    pub fn get_tree(&self, root_id: &str) -> Result<Option<GoalTree>, StorageError> {
        self.ensure_connection()?;
        match self.get_row(sql::GET_TREE, vec![text(root_id)])? {
            Some(row) => Ok(Some(self.tree_from_row(row)?)),
            None => Ok(None),
        }
    }

    fn tree_from_row(&self, row: Object) -> Result<GoalTree, StorageError> {
        let root = row.get("root_id").cloned().unwrap_or_default();
        let nodes = self.all(sql::GET_NODES_BY_ROOT, vec![root])?;
        Ok(build_tree(&(row, nodes))?)
    }

    fn trees_from_rows(&self, rows: Vec<Object>) -> Result<Vec<GoalTree>, StorageError> {
        rows.into_iter()
            .map(|row| self.tree_from_row(row))
            .collect()
    }

    /// A node's status, result and error; the start and completion times follow the status.
    pub fn update_node_status(
        &self,
        node_id: &str,
        status: &str,
        update: NodeUpdate,
    ) -> Result<(), StorageError> {
        let handle = self.ensure_connection()?;
        let now = sb_rt::date_now();
        self.statement(sql::UPDATE_NODE_STATUS)?;
        let executing = status == "executing";
        if executing {
            self.statement(sql::SET_NODE_STARTED_AT)?;
        }
        let settled = matches!(status, "completed" | "failed" | "skipped");
        if settled {
            self.statement(sql::SET_NODE_COMPLETED_AT)?;
        }
        let params = vec![
            text(status),
            or_null(update.result.as_ref()),
            or_null(update.error.as_ref()),
            Value::Number(now),
            Value::Number(update.retry_count.unwrap_or(0.0)),
            Value::Number(update.redecomposition_count.unwrap_or(0.0)),
            update
                .review_status
                .map_or_else(|| text("none"), Value::String),
            Value::Number(update.review_iterations.unwrap_or(0.0)),
            text(node_id),
        ];
        let timing = [Value::Number(now), text(node_id)];
        self.db.with(handle, move |c| {
            transaction(c, || {
                sb_sqlite::run(c, sql::UPDATE_NODE_STATUS.sql, &params)?;
                if executing {
                    sb_sqlite::run(c, sql::SET_NODE_STARTED_AT.sql, &timing)?;
                }
                if settled {
                    sb_sqlite::run(c, sql::SET_NODE_COMPLETED_AT.sql, &timing)?;
                }
                Ok(())
            })
        })?;
        Ok(())
    }

    /// The newest fifty trees of a session.
    pub fn get_trees_by_session(&self, session_id: &str) -> Result<Vec<GoalTree>, StorageError> {
        self.ensure_connection()?;
        let rows = self.all(sql::GET_TREES_BY_SESSION, vec![text(session_id)])?;
        self.trees_from_rows(rows)
    }

    /// Deletes a tree; its nodes go by the foreign key.
    pub fn delete_tree(&self, root_id: &str) -> Result<(), StorageError> {
        self.ensure_connection()?;
        self.run(sql::DELETE_TREE, vec![text(root_id)])?;
        Ok(())
    }

    /// Writes the tree row in place and the nodes one by one. The original's `tree_status` is
    /// `"pending"` when not given.
    pub fn upsert_tree(
        &self,
        tree: &GoalTree,
        tree_status: Option<&str>,
    ) -> Result<(), StorageError> {
        let handle = self.ensure_connection()?;
        let now = sb_rt::date_now();
        self.statement(sql::UPSERT_TREE)?;
        let params = vec![
            text(&tree.root_id),
            text(&tree.session_id),
            Value::String(tree.task_description.clone()),
            text(tree_status.unwrap_or("pending")),
            Value::Number(tree.created_at),
            Value::Number(now),
            or_null(tree.plan_summary.as_ref()),
        ];
        let known = self.statement(sql::UPSERT_NODE).map(|_| ());
        let nodes = tree
            .nodes
            .iter()
            .map(|(_, node)| node_params(&tree.root_id, node))
            .collect::<Result<Vec<_>, _>>()?;
        let outcome = self.db.with(handle, move |c| {
            transaction(c, || {
                sb_sqlite::run(c, sql::UPSERT_TREE.sql, &params)?;
                if known.is_err() {
                    // Thrown inside the transaction, which rolls back.
                    return Err(DbError::Error("Statement not found: upsertNode".to_owned()));
                }
                for params in &nodes {
                    sb_sqlite::run(c, sql::UPSERT_NODE.sql, params)?;
                }
                Ok(())
            })
        });
        Ok(outcome?)
    }

    /// The twenty most recent trees still `executing`.
    pub fn get_interrupted_trees(&self) -> Result<Vec<GoalTree>, StorageError> {
        self.ensure_connection()?;
        let rows = self.all(sql::GET_INTERRUPTED_TREES, Vec::new())?;
        self.trees_from_rows(rows)
    }

    pub fn update_tree_status(&self, root_id: &str, status: &str) -> Result<(), StorageError> {
        self.ensure_connection()?;
        let now = sb_rt::date_now();
        self.run(
            sql::UPDATE_TREE_STATUS,
            vec![text(status), Value::Number(now), text(root_id)],
        )?;
        Ok(())
    }

    /// Deletes settled trees older than `max_age_ms` (seven days when not given); returns how
    /// many.
    pub fn prune_old_trees(&self, max_age_ms: Option<f64>) -> Result<usize, StorageError> {
        self.ensure_connection()?;
        let cutoff = sb_rt::date_now() - max_age_ms.unwrap_or(7.0 * 24.0 * 60.0 * 60.0 * 1000.0);
        self.run(sql::PRUNE_OLD_TREES, vec![Value::Number(cutoff)])
    }

    /// Deletes `executing` and `paused` trees in which nothing changed within `max_age_ms`,
    /// except the roots in `keep_root_ids`.
    pub fn prune_stale_active_trees(
        &self,
        max_age_ms: f64,
        keep_root_ids: &HashSet<String>,
        now: Option<f64>,
    ) -> Result<usize, StorageError> {
        let handle = self.ensure_connection()?;
        let cutoff = now.unwrap_or_else(sb_rt::date_now) - max_age_ms;
        let remove_nodes = self.statement(sql::DELETE_NODES_BY_ROOT).map(|_| ());
        let keep = keep_root_ids.clone();
        let outcome = self.db.with(handle, move |c| {
            let cutoffs = [Value::Number(cutoff), Value::Number(cutoff)];
            let stale = sb_sqlite::all(c, sql::STALE_ACTIVE_TREES, &cutoffs)?;
            sb_sqlite::check(c, sql::REMOVE_TREE)?;
            transaction(c, || {
                let mut pruned = 0;
                for row in &stale {
                    let root = row.get("root_id").cloned().unwrap_or_default();
                    if root
                        .as_str()
                        .is_some_and(|id| keep.contains(&id.to_string_lossy()))
                    {
                        continue;
                    }
                    if remove_nodes.is_err() {
                        return Err(DbError::Error(
                            "Statement not found: deleteNodesByRoot".to_owned(),
                        ));
                    }
                    let params = [root];
                    sb_sqlite::run(c, sql::DELETE_NODES_BY_ROOT.sql, &params)?;
                    pruned += sb_sqlite::run(c, sql::REMOVE_TREE, &params)?;
                }
                Ok(pruned)
            })
        });
        Ok(outcome?)
    }
}
