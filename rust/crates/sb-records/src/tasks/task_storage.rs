//! `tasks/task-storage.ts`: tasks and their progress in `tasks.db`.
//!
//! The methods take `&self`: the store is shared. Every statement runs on the database thread
//! and is waited for; no call is a yield point.

mod lineage_repository;
mod retention;
mod row_codec;
mod schema;
mod task_repository;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use sb_js::json::{Object, Value};
use sb_sqlite::{Connection, Db, DbError, Handle, SqliteProfile};

use crate::store_error::StoreError;
use crate::tasks::chat_work_store::{ChatWorkStore, keep_chat_work_in, release_chat_work};

pub use lineage_repository::UserChat;
pub use retention::{PruneHistory, Pruned};

pub const DEFAULT_DB_PATH: &str = "./data/tasks.db";

type Result<T> = std::result::Result<T, StoreError>;

fn text(value: &str) -> Value {
    Value::from(value)
}

/// A prepared statement, on the connection it was prepared on.
struct Prepared {
    db: Db,
    connection: Handle,
    sql: &'static str,
}

impl Prepared {
    fn sql(&self) -> &'static str {
        self.sql
    }

    fn run(&self, params: Vec<Value>) -> Result<usize> {
        let sql = self.sql;
        Ok(self
            .db
            .with(&self.connection, move |c| sb_sqlite::run(c, sql, &params))?)
    }

    fn get(&self, params: Vec<Value>) -> Result<Option<Object>> {
        let sql = self.sql;
        Ok(self
            .db
            .with(&self.connection, move |c| sb_sqlite::get(c, sql, &params))?)
    }

    fn all(&self, params: Vec<Value>) -> Result<Vec<Object>> {
        let sql = self.sql;
        Ok(self
            .db
            .with(&self.connection, move |c| sb_sqlite::all(c, sql, &params))?)
    }
}

pub struct TaskStorage {
    db: Db,
    path: String,
    strada_home: Option<String>,
    connection: RefCell<Option<Handle>>,
    /// The `statements` map of the original: each prepared statement with the connection it
    /// was prepared on.
    statements: RefCell<HashMap<&'static str, Handle>>,
    chat_work: RefCell<Option<Rc<ChatWorkStore>>>,
}

impl TaskStorage {
    pub fn new(db: Db, path: impl Into<String>) -> Self {
        TaskStorage {
            db,
            path: path.into(),
            strada_home: None,
            connection: RefCell::new(None),
            statements: RefCell::default(),
            chat_work: RefCell::new(None),
        }
    }

    /// Looks for the maintenance lock here and not in the home the environment names.
    pub fn with_strada_home(mut self, home: impl Into<String>) -> Self {
        self.strada_home = Some(home.into());
        self
    }

    /// Opens the database, brings its schema up to date and prepares the statements.
    pub fn initialize(&self) -> Result<()> {
        let dir = sb_js::path::dirname(&self.path);
        if !dir.is_empty() && dir != "." && !Path::new(&dir).exists() {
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
            sb_sqlite::configure_sqlite_pragmas(c, &name, SqliteProfile::Tasks, &home)?;
            sb_sqlite::exec(c, schema::SCHEMA_SQL)?;
            schema::migrate_legacy_schema(c)?;
            // After migration so a legacy table has the column before the index lands.
            sb_sqlite::exec(c, schema::PARENT_INDEX)
        })?;
        for statement in schema::STATEMENTS {
            self.db
                .with(&connection, move |c| sb_sqlite::check(c, statement.sql))?;
            self.statements
                .borrow_mut()
                .insert(statement.name, connection.clone());
        }
        let chat_work = Rc::new(ChatWorkStore::new(self.db.clone(), connection)?);
        *self.chat_work.borrow_mut() = Some(Rc::clone(&chat_work));
        keep_chat_work_in(chat_work);
        Ok(())
    }

    /// Closes the database. Closing twice does nothing.
    pub fn close(&self) -> Result<()> {
        if let Some(chat_work) = self.chat_work.borrow().as_ref() {
            release_chat_work(chat_work);
        }
        self.statements.borrow_mut().clear();
        let connection = self.connection.borrow().clone();
        if let Some(connection) = connection {
            self.db.close(&connection)?;
        }
        *self.connection.borrow_mut() = None;
        Ok(())
    }

    fn ensure_connection(&self) -> Result<()> {
        if self.connection.borrow().is_none() {
            return Err(DbError::Error(
                "TaskStorage not initialized. Call initialize() first.".to_owned(),
            )
            .into());
        }
        Ok(())
    }

    fn statement(&self, statement: schema::Statement) -> Result<Prepared> {
        let connection = self
            .statements
            .borrow()
            .get(statement.name)
            .cloned()
            .ok_or_else(|| DbError::Error(format!("Statement not found: {}", statement.name)))?;
        Ok(Prepared {
            db: self.db.clone(),
            connection,
            sql: statement.sql,
        })
    }

    /// The chat work store of the connection; there once `initialize` got through.
    fn chat_work(&self, member: &str) -> Result<Rc<ChatWorkStore>> {
        self.chat_work.borrow().clone().ok_or_else(|| {
            crate::store_error::type_error(&format!(
                "Cannot read properties of undefined (reading '{member}')"
            ))
        })
    }

    /// Runs `job` on the database thread with the connection.
    fn on_database<R: Send + 'static>(
        &self,
        job: impl FnOnce(&Connection) -> std::result::Result<R, DbError> + Send + 'static,
    ) -> Result<R> {
        self.ensure_connection()?;
        let connection = self.connection.borrow().clone();
        match connection {
            Some(connection) => Ok(self.db.with(&connection, job)?),
            None => Err(DbError::Error(
                "TaskStorage not initialized. Call initialize() first.".to_owned(),
            )
            .into()),
        }
    }

    /// `this.db.prepare(sql).run(...)`, of a statement that is not kept.
    fn run_unprepared<const N: usize>(&self, sql: &'static str, params: [Value; N]) -> Result<()> {
        self.on_database(move |c| sb_sqlite::run(c, sql, &params).map(drop))
    }
}
