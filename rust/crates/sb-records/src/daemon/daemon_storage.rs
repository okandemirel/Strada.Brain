//! `daemon/daemon-storage.ts`: the daemon subsystem's one SQLite file, `daemon.db`.
//!
//! The methods take `&self`: the store is shared, and a wallet transaction calls back into it.
//! Every statement runs on the database thread and is waited for; no call is a yield point.

mod approval_repo;
mod history_repo;
mod ledger_repo;
mod notification_repo;
mod schema;
mod state_repo;
mod wallet_repo;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::traits::{SpendLedger, SpendLedgerInsertBudgetEntryEntry};
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_js::{ErrorKind, JsError, JsString};
use sb_sqlite::{Connection, Db, DbError, Handle};

pub use history_repo::{ProjectHistoryQuery, ProjectHistoryRow, TriggerFireInsert};
pub use ledger_repo::{
    BudgetEntryInsert, BudgetTotal, DailySpend, LedgerRetention, PrunedLedgers, SourcedBudgetEntry,
};
pub use notification_repo::{BufferInsert, NotificationInsert};
pub use state_repo::CircuitSnapshot;
pub use wallet_repo::{BudgetOwner, BudgetReservation, BudgetReservationUpsert};

/// What the storage throws.
#[derive(Debug, thiserror::Error)]
pub enum DaemonStorageError {
    #[error("{0}")]
    Db(#[from] DbError),
    /// A `JSON.parse` or `JSON.stringify` of a column.
    #[error("{}", .0.message)]
    Js(#[from] JsError),
}

impl DaemonStorageError {
    /// `error.name`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Db(e) => e.name(),
            Self::Js(e) => match e.kind {
                ErrorKind::SyntaxError => "SyntaxError",
                ErrorKind::TypeError => "TypeError",
                ErrorKind::RangeError => "RangeError",
            },
        }
    }
}

impl From<DaemonStorageError> for AppError {
    fn from(error: DaemonStorageError) -> Self {
        AppError {
            name: error.name().to_owned(),
            message: error.to_string(),
            code: match &error {
                DaemonStorageError::Db(e) => e.code().map(str::to_owned),
                DaemonStorageError::Js(_) => None,
            },
            spend: None,
            class: None,
        }
    }
}

type Result<T> = std::result::Result<T, DaemonStorageError>;

pub struct DaemonStorage {
    db: Db,
    path: String,
    strada_home: Option<String>,
    connection: RefCell<Option<Handle>>,
    /// The `stmts` of the original: each prepared statement with the connection it was
    /// prepared on. `close` keeps them, so after another `initialize` those of the two
    /// migrations still belong to the closed connection.
    statements: RefCell<HashMap<&'static str, Handle>>,
    /// The watermark of the history store that all writers of this storage share.
    history_watermark: Rc<Cell<Option<f64>>>,
}

impl DaemonStorage {
    pub fn new(db: Db, path: impl Into<String>) -> Self {
        DaemonStorage {
            db,
            path: path.into(),
            strada_home: None,
            connection: RefCell::new(None),
            statements: RefCell::default(),
            history_watermark: Rc::default(),
        }
    }

    /// Looks for the maintenance lock here and not in the home the environment names.
    pub fn with_strada_home(mut self, home: impl Into<String>) -> Self {
        self.strada_home = Some(home.into());
        self
    }

    /// The database thread the connection of `get_database` lives on.
    pub fn db(&self) -> &Db {
        &self.db
    }

    /// The connection, for the agent registry, which shares `daemon.db`.
    pub fn get_database(&self) -> Result<Handle> {
        self.connection.borrow().clone().ok_or_else(|| {
            DbError::Error("DaemonStorage not initialized. Call initialize() first.".to_owned())
                .into()
        })
    }

    pub(crate) fn history_watermark(&self) -> Rc<Cell<Option<f64>>> {
        Rc::clone(&self.history_watermark)
    }

    /// `assertOpen`, then the connection.
    fn open_connection(&self) -> Result<Handle> {
        self.connection.borrow().clone().ok_or_else(|| {
            DbError::Error("DaemonStorage is not initialized. Call initialize() first.".to_owned())
                .into()
        })
    }

    /// `this.stmts.<name>`, about to have `method` read from it.
    fn statement(&self, name: &str, method: &str) -> Result<Handle> {
        self.statements.borrow().get(name).cloned().ok_or_else(|| {
            DbError::Type(format!(
                "Cannot read properties of undefined (reading '{method}')"
            ))
            .into()
        })
    }

    /// A statement behind one of the two budget migrations, which says so when it is missing.
    fn migrated(&self, name: &str, which: Migration) -> Result<Handle> {
        self.statements.borrow().get(name).cloned().ok_or_else(|| {
            DbError::Error(
                match which {
                    Migration::Agent => {
                        "Agent budget migration not applied. Call migrateAgentBudget() first."
                    }
                    Migration::Source => {
                        "Budget source migration not applied. Call migrateBudgetSource() first."
                    }
                }
                .to_owned(),
            )
            .into()
        })
    }

    /// `db.prepare(sql)` kept under `name`.
    fn prepare(&self, connection: &Handle, name: &'static str, sql: &'static str) -> Result<()> {
        self.db
            .with(connection, move |c| sb_sqlite::check(c, sql))?;
        self.statements
            .borrow_mut()
            .insert(name, connection.clone());
        Ok(())
    }

    fn with<R: Send + 'static>(
        &self,
        connection: &Handle,
        job: impl FnOnce(&Connection) -> std::result::Result<R, DbError> + Send + 'static,
    ) -> Result<R> {
        Ok(self.db.with(connection, job)?)
    }

    fn run_on(&self, connection: &Handle, sql: &'static str, params: Vec<Value>) -> Result<usize> {
        self.with(connection, move |c| sb_sqlite::run(c, sql, &params))
    }

    fn get_on(
        &self,
        connection: &Handle,
        sql: &'static str,
        params: Vec<Value>,
    ) -> Result<Option<Object>> {
        self.with(connection, move |c| sb_sqlite::get(c, sql, &params))
    }

    fn all_on(
        &self,
        connection: &Handle,
        sql: &'static str,
        params: Vec<Value>,
    ) -> Result<Vec<Object>> {
        self.with(connection, move |c| sb_sqlite::all(c, sql, &params))
    }
}

#[derive(Clone, Copy)]
enum Migration {
    Agent,
    Source,
}

/// A number column; SQL NULL and what is no number read as 0.
fn number(row: &Object, key: &str) -> f64 {
    row.get(key).and_then(Value::as_number).unwrap_or(0.0)
}

fn optional_number(row: &Object, key: &str) -> Option<f64> {
    row.get(key).and_then(Value::as_number)
}

fn js_text(row: &Object, key: &str) -> Option<JsString> {
    match row.get(key) {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => Some(number_to_string(*n).into()),
        _ => None,
    }
}

fn optional_text(row: &Object, key: &str) -> Option<String> {
    js_text(row, key).map(|s| s.to_string_lossy())
}

fn text(row: &Object, key: &str) -> String {
    optional_text(row, key).unwrap_or_default()
}

/// `value ?? null`.
fn or_null<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Null, Into::into)
}

impl SpendLedger for DaemonStorage {
    fn insert_budget_entry(
        &self,
        entry: SpendLedgerInsertBudgetEntryEntry,
    ) -> std::result::Result<(), AppError> {
        Ok(DaemonStorage::insert_budget_entry(
            self,
            &BudgetEntryInsert {
                cost_usd: entry.cost_usd,
                model: entry.model,
                tokens_in: entry.tokens_in,
                tokens_out: entry.tokens_out,
                trigger_name: entry.trigger_name,
                timestamp: entry.timestamp,
            },
        )?)
    }

    fn sum_budget_since(&self, since_ms: f64) -> std::result::Result<f64, AppError> {
        Ok(DaemonStorage::sum_budget_since(self, since_ms)?)
    }

    fn sum_budget_for_source(
        &self,
        source: String,
        window_start: f64,
    ) -> std::result::Result<f64, AppError> {
        Ok(DaemonStorage::sum_budget_for_source(
            self,
            &source,
            window_start,
        )?)
    }

    fn set_daemon_state(&self, key: String, value: String) -> std::result::Result<(), AppError> {
        Ok(DaemonStorage::set_daemon_state(self, &key, &value)?)
    }

    fn get_daemon_state(&self, key: String) -> std::result::Result<Option<String>, AppError> {
        Ok(DaemonStorage::get_daemon_state(self, &key)?)
    }
}
