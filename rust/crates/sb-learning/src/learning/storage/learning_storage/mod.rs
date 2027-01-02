//! `learning/storage/learning-storage.ts`: SQLite storage of the learning system, `learning.db`.
//!
//! The methods take `&self`: the store is shared, and its flush timer holds it. Every statement
//! runs on the database thread and is waited for; no call is a yield point.

mod batch_writer;
mod ownership;
mod read_models;
mod repo;
mod rows;
mod schema;
mod sql;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::learning::types::{Observation, Trajectory};
use sb_js::json::{Object, Value};
use sb_js::{ErrorKind, JsError};
use sb_rt::TimerHandle;
use sb_sqlite::{Connection, Db, DbError, Handle, SqliteProfile};

pub use ownership::{ArtifactSweep, InstinctSweep};
pub use read_models::{
    FeedbackCounts, HealthAggregates, InstinctPerformance, InstinctSummary, LearningStats,
    RecentFeedback,
};
pub use repo::evolution::{ArtifactFilter, ArtifactVisibility};
pub use repo::experience::{ReplayQuery, TrajectoryQuery, TrajectoryScore};
pub use repo::feedback::{FeedbackByInstinct, FeedbackRecord, Intervention, InterventionLog};
pub use repo::instinct::{InstinctFilter, RetireOptions, Retirement, ScopeQuery, Visibility};
pub use repo::ledger::{
    CreditFilter, CreditSource, CreditSplit, ExposureCoverage, ExposureEntry, ExposureFilter,
    ExposureJudgement, InstinctCreditRecord, JudgedAs, LifecycleEntry, LifecycleFilter,
    ResponseAttributionRow, StoredCredit, TrustSignal, TrustSignalEntry, WarnedRule, WeeklyCounter,
    WeeklyEvent,
};
pub use repo::scope::{InstinctScope, StoredScope};

/// What the storage throws.
#[derive(Debug, thiserror::Error)]
pub enum LearningStorageError {
    #[error("{0}")]
    Db(#[from] DbError),
    /// A `JSON.parse` or `JSON.stringify` of a column, or a redaction.
    #[error("{}", .0.message)]
    Js(#[from] JsError),
    #[error("LearningStorage not initialized. Call initialize() first.")]
    NotInitialized,
    #[error("Statement not found: {0}")]
    StatementNotFound(&'static str),
    #[error("Invalid status: {0}")]
    InvalidStatus(String),
}

impl LearningStorageError {
    /// `error.name`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Db(e) => e.name(),
            Self::Js(e) => match e.kind {
                ErrorKind::SyntaxError => "SyntaxError",
                ErrorKind::TypeError => "TypeError",
                ErrorKind::RangeError => "RangeError",
            },
            Self::NotInitialized | Self::StatementNotFound(_) | Self::InvalidStatus(_) => "Error",
        }
    }
}

impl From<LearningStorageError> for AppError {
    fn from(error: LearningStorageError) -> Self {
        AppError {
            name: error.name().to_owned(),
            message: error.to_string(),
            code: match &error {
                LearningStorageError::Db(e) => e.code().map(str::to_owned),
                _ => None,
            },
            spend: None,
            class: None,
        }
    }
}

type Result<T> = std::result::Result<T, LearningStorageError>;

struct Inner {
    db: Db,
    db_path: String,
    strada_home: Option<String>,
    connection: RefCell<Option<Handle>>,
    /// The names of the prepared statements the original keeps.
    statements: RefCell<HashSet<&'static str>>,
    observation_buffer: RefCell<Vec<Observation>>,
    trajectory_buffer: RefCell<Vec<Trajectory>>,
    /// The last counted session of each instinct.
    last_counted_session: RefCell<HashMap<String, String>>,
    flush_timer: RefCell<Option<TimerHandle>>,
    /// Every instinct column but `embedding`, as a select list.
    instinct_columns_no_embedding: RefCell<Option<String>>,
}

#[derive(Clone)]
pub struct LearningStorage {
    inner: Rc<Inner>,
}

impl LearningStorage {
    /// `new LearningStorage(dbPath)`; `db` is the database thread. The original's default
    /// path is `./data/learning.db`.
    pub fn new(db: Db, db_path: impl Into<String>) -> Self {
        Self::build(db, db_path.into(), None)
    }

    /// Looks for the maintenance lock here and not in the home the environment names.
    pub fn with_strada_home(db: Db, db_path: impl Into<String>, home: impl Into<String>) -> Self {
        Self::build(db, db_path.into(), Some(home.into()))
    }

    fn build(db: Db, db_path: String, strada_home: Option<String>) -> Self {
        LearningStorage {
            inner: Rc::new(Inner {
                db,
                db_path,
                strada_home,
                connection: RefCell::new(None),
                statements: RefCell::default(),
                observation_buffer: RefCell::default(),
                trajectory_buffer: RefCell::default(),
                last_counted_session: RefCell::default(),
                flush_timer: RefCell::new(None),
                instinct_columns_no_embedding: RefCell::new(None),
            }),
        }
    }

    /// Opens the database, brings the schema up to date and starts the flush timer. Must run
    /// inside the `sb_rt` runtime.
    pub fn initialize(&self) -> Result<()> {
        let inner = &self.inner;
        inner.instinct_columns_no_embedding.replace(None);
        let home = inner
            .strada_home
            .clone()
            .unwrap_or_else(sb_sqlite::current_strada_home);
        // Asked before the open: `new Database` creates the file.
        sb_sqlite::assert_no_maintenance_exclusion(&home, &format!("open {}", inner.db_path))?;
        if inner.connection.borrow().is_some() {
            self.close()?;
        }
        let dir = sb_js::path::dirname(&inner.db_path);
        if !dir.is_empty() && dir != "." && !Path::new(&dir).exists() {
            sb_sqlite::make_dirs(&dir)?;
        }
        let handle = inner.db.open(&inner.db_path)?;
        inner.connection.replace(Some(handle));
        let name = sb_js::trim(&inner.db_path).to_owned();
        self.with(move |c| {
            sb_sqlite::configure_sqlite_pragmas(c, &name, SqliteProfile::Learning, &home)
        })?;
        self.exec(sql::SCHEMA_SQL)?;
        self.migrate_schema()?;
        // Neither sweep is fatal: the reads refuse what a failed one leaves behind.
        let _ = self.quarantine_ownerless_private_instincts();
        let _ = self.quarantine_unowned_runtime_artifacts();
        self.prepare_statements()?;
        self.start_batch_flush_timer();
        Ok(())
    }

    /// The database thread and connection, for the migration runner.
    pub fn get_database(&self) -> Option<(Db, Handle)> {
        let handle = self.inner.connection.borrow().clone()?;
        Some((self.inner.db.clone(), handle))
    }

    /// Stops the timer, writes what is buffered and closes. A failed flush leaves it open.
    pub fn close(&self) -> Result<()> {
        self.stop_batch_flush_timer();
        self.flush_batches()?;
        self.inner.statements.borrow_mut().clear();
        let handle = self.inner.connection.borrow().clone();
        if let Some(handle) = handle {
            self.inner.db.close(&handle)?;
        }
        self.inner.connection.replace(None);
        Ok(())
    }

    /// Prepares the statements the original keeps, in its order: the first that fails ends it,
    /// and those before it stay usable.
    fn prepare_statements(&self) -> Result<()> {
        use repo::{error_knowledge, experience, instinct, ledger};
        let get_instinct = instinct::get_instinct_sql();
        for (name, sql) in [
            ("insertInstinct", instinct::INSERT_INSTINCT),
            ("updateInstinct", instinct::UPDATE_INSTINCT),
            ("getInstinct", get_instinct.as_str()),
            ("listInstincts", instinct::LIST_INSTINCTS),
            ("insertTrajectory", batch_writer::INSERT_TRAJECTORY),
            ("insertJunction", batch_writer::INSERT_JUNCTION),
            ("getUnprocessedTrajectories", experience::GET_UNPROCESSED),
            ("upsertErrorPattern", error_knowledge::UPSERT_ERROR_PATTERN),
            ("insertObservation", batch_writer::INSERT_OBSERVATION),
            (
                "getUnprocessedObservations",
                error_knowledge::GET_UNPROCESSED,
            ),
            ("insertVerdict", ledger::INSERT_VERDICT),
        ] {
            let sql = sql.to_owned();
            self.with(move |c| sb_sqlite::check(c, &sql))?;
            self.inner.statements.borrow_mut().insert(name);
        }
        Ok(())
    }

    fn ensure_connection(&self) -> Result<Handle> {
        self.inner
            .connection
            .borrow()
            .clone()
            .ok_or(LearningStorageError::NotInitialized)
    }

    fn get_statement(&self, name: &'static str) -> Result<()> {
        if self.inner.statements.borrow().contains(name) {
            Ok(())
        } else {
            Err(LearningStorageError::StatementNotFound(name))
        }
    }

    // ─── Statements ──────────────────────────────────────────────────────────

    fn with<R: Send + 'static>(
        &self,
        job: impl FnOnce(&Connection) -> std::result::Result<R, DbError> + Send + 'static,
    ) -> Result<R> {
        let handle = self.ensure_connection()?;
        Ok(self.inner.db.with(&handle, job)?)
    }

    fn exec(&self, sql: impl Into<String>) -> Result<()> {
        let sql = sql.into();
        self.with(move |c| sb_sqlite::exec(c, &sql))
    }

    fn run(&self, sql: impl Into<String>, params: Vec<Value>) -> Result<usize> {
        let sql = sql.into();
        self.with(move |c| sb_sqlite::run(c, &sql, &params))
    }

    fn get(&self, sql: impl Into<String>, params: Vec<Value>) -> Result<Option<Object>> {
        let sql = sql.into();
        self.with(move |c| sb_sqlite::get(c, &sql, &params))
    }

    fn all(&self, sql: impl Into<String>, params: Vec<Value>) -> Result<Vec<Object>> {
        let sql = sql.into();
        self.with(move |c| sb_sqlite::all(c, &sql, &params))
    }

    fn pragma(&self, source: &'static str) -> Result<Vec<Object>> {
        self.with(move |c| sb_sqlite::pragma(c, source))
    }

    /// `db.transaction(body)()`.
    fn transaction<T>(&self, body: impl FnOnce() -> Result<T>) -> Result<T> {
        self.exec("BEGIN")?;
        let outcome = body().and_then(|value| {
            self.exec("COMMIT")?;
            Ok(value)
        });
        if outcome.is_err() {
            // SQLite ends the transaction by itself on some errors.
            self.with(|c| {
                if c.is_autocommit() {
                    Ok(())
                } else {
                    sb_sqlite::exec(c, "ROLLBACK")
                }
            })?;
        }
        outcome
    }
}
