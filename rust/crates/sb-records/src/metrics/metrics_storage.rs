//! `metrics/metrics-storage.ts`: task and retrieval metrics in `learning.db`, on a connection
//! of its own. No call is a yield point.

mod aggregation;
mod retention;
mod retrieval_repo;
mod schema;
mod task_repo;

use std::cell::{Cell, RefCell};

use sb_js::json::{Object, Value};
use sb_sqlite::{Connection, Db, DbError, Handle, SqliteProfile};

use crate::store_error::{StoreError, type_error};

type Result<T> = std::result::Result<T, StoreError>;

const DAY_MS: f64 = 86_400_000.0;

/// How long raw metric rows are kept before they are folded into the rollups.
pub const DEFAULT_METRICS_RETENTION_DAYS: f64 = 90.0;

/// Start of the UTC day containing `ms`.
fn day_start(ms: f64) -> f64 {
    (ms / DAY_MS).floor() * DAY_MS
}

const NOT_INITIALIZED: &str = "MetricsStorage not initialized. Call initialize() first.";

/// The prepared statements, each with the connection it was prepared on.
#[derive(Default)]
struct Statements {
    insert: Option<Handle>,
    insert_retrieval: Option<Handle>,
    instinct_leaderboard: Option<Handle>,
}

pub struct MetricsStorage {
    db: Db,
    path: String,
    strada_home: Option<String>,
    connection: RefCell<Option<Handle>>,
    statements: RefCell<Statements>,
    last_retention_at: Cell<f64>,
}

/// A call of a statement that was never prepared.
fn prepared(statement: Option<Handle>, call: &str) -> Result<Handle> {
    statement.ok_or_else(|| {
        type_error(&format!(
            "Cannot read properties of undefined (reading '{call}')"
        ))
    })
}

impl MetricsStorage {
    pub fn new(db: Db, path: impl Into<String>) -> Self {
        MetricsStorage {
            db,
            path: path.into(),
            strada_home: None,
            connection: RefCell::new(None),
            statements: RefCell::default(),
            last_retention_at: Cell::new(0.0),
        }
    }

    /// Looks for the maintenance lock here and not in the home the environment names.
    pub fn with_strada_home(mut self, home: impl Into<String>) -> Self {
        self.strada_home = Some(home.into());
        self
    }

    /// Opens the database, creates the tables and makes the first retention pass.
    pub fn initialize(&self) -> Result<()> {
        let dir = sb_js::path::dirname(&self.path);
        if !dir.is_empty() && dir != "." {
            sb_sqlite::make_dirs(&dir)?;
        }
        let connection = self.db.open(&self.path)?;
        *self.connection.borrow_mut() = Some(connection.clone());
        let home = self
            .strada_home
            .clone()
            .unwrap_or_else(sb_sqlite::current_strada_home);
        let name = self.path.clone();
        self.db.with(&connection, move |c| {
            sb_sqlite::configure_sqlite_pragmas(c, &name, SqliteProfile::Learning, &home)?;
            sb_sqlite::exec(c, schema::METRICS_SCHEMA_SQL)?;
            // A store written before a column existed keeps its rows.
            schema::add_missing_columns(c)
        })?;
        self.prepare(&connection, schema::INSERT)?;
        self.statements.borrow_mut().insert = Some(connection.clone());
        self.prepare(&connection, schema::INSERT_RETRIEVAL)?;
        self.statements.borrow_mut().insert_retrieval = Some(connection.clone());
        self.prepare(&connection, schema::INSTINCT_LEADERBOARD)?;
        self.statements.borrow_mut().instinct_leaderboard = Some(connection);
        self.apply_retention(None)
    }

    /// Closes the database connection.
    pub fn close(&self) -> Result<()> {
        *self.statements.borrow_mut() = Statements::default();
        let connection = self.connection.borrow().clone();
        if let Some(connection) = connection {
            self.db.close(&connection)?;
        }
        *self.connection.borrow_mut() = None;
        Ok(())
    }

    fn prepare(&self, connection: &Handle, sql: &'static str) -> Result<()> {
        Ok(self
            .db
            .with(connection, move |c| sb_sqlite::check(c, sql))?)
    }

    fn ensure_connection(&self) -> Result<()> {
        if self.connection.borrow().is_none() || self.statements.borrow().insert.is_none() {
            return Err(DbError::Error(NOT_INITIALIZED.to_owned()).into());
        }
        Ok(())
    }

    /// Runs `job` on the database thread with the connection.
    fn on_database<R: Send + 'static>(
        &self,
        job: impl FnOnce(&Connection) -> std::result::Result<R, DbError> + Send + 'static,
    ) -> Result<R> {
        let connection = self.connection.borrow().clone();
        let connection = connection.ok_or_else(|| DbError::Error(NOT_INITIALIZED.to_owned()))?;
        Ok(self.db.with(&connection, job)?)
    }

    fn run_prepared(
        &self,
        statement: Option<Handle>,
        sql: &'static str,
        params: Vec<Value>,
    ) -> Result<()> {
        let connection = prepared(statement, "run")?;
        self.db
            .with(&connection, move |c| sb_sqlite::run(c, sql, &params))?;
        Ok(())
    }

    fn insert_task(&self, params: Vec<Value>) -> Result<()> {
        let statement = self.statements.borrow().insert.clone();
        self.run_prepared(statement, schema::INSERT, params)
    }

    fn insert_retrieval(&self, params: Vec<Value>) -> Result<()> {
        let statement = self.statements.borrow().insert_retrieval.clone();
        self.run_prepared(statement, schema::INSERT_RETRIEVAL, params)
    }

    fn leaderboard(&self, params: Vec<Value>) -> Result<Vec<Object>> {
        let statement = self.statements.borrow().instinct_leaderboard.clone();
        let connection = prepared(statement, "all")?;
        Ok(self.db.with(&connection, move |c| {
            sb_sqlite::all(c, schema::INSTINCT_LEADERBOARD, &params)
        })?)
    }
}
