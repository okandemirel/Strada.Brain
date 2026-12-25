//! `intelligence/framework/framework-knowledge-store.ts`: versioned API snapshots in SQLite.
//!
//! Every statement and transaction runs on the database thread as one blocking call, so nothing
//! here is a yield point. `Date.now()` is read on the spine before the call that binds it.

mod bindings;
mod codec;
mod schema;
mod snapshots;
mod sync_meta;

pub use codec::compute_snapshot_fingerprint;
pub use codec::{snapshot_from_json, snapshot_json};

use sb_js::JsError;
use sb_js::json::{Object, Value};
use sb_sqlite::{Connection, Db, DbError, Handle, SqliteProfile, exec, run};

/// What a call of the store throws; the message is the original's.
#[derive(Clone, Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{}", .0.message())]
    Db(#[from] DbError),
    #[error("{}", .0.message)]
    Js(#[from] JsError),
}

pub struct FrameworkKnowledgeStore {
    db: Db,
    handle: Handle,
}

impl FrameworkKnowledgeStore {
    /// Opens the database, making its folder.
    ///
    /// # Errors
    ///
    /// A folder or file that cannot be made, or a maintenance that holds the databases.
    pub fn new(db: Db, db_path: &str) -> Result<Self, StoreError> {
        sb_sqlite::make_dirs(&sb_js::path::dirname(db_path))?;
        let handle = db.open(db_path)?;
        let home = sb_sqlite::current_strada_home();
        let name = db_path.to_owned();
        db.with(&handle, move |c| {
            sb_sqlite::configure_sqlite_pragmas(c, &name, SqliteProfile::Balanced, &home)
        })?;
        Ok(Self { db, handle })
    }

    fn with<R: Send + 'static>(
        &self,
        job: impl FnOnce(&Connection) -> Result<R, DbError> + Send + 'static,
    ) -> Result<R, StoreError> {
        Ok(self.db.with(&self.handle, job)?)
    }

    /// Closes the database.
    ///
    /// # Errors
    ///
    /// What SQLite refuses.
    pub fn close(&self) -> Result<(), StoreError> {
        Ok(self.db.close(&self.handle)?)
    }
}

/// `db.transaction(body)()`.
fn transaction<T>(c: &Connection, body: impl FnOnce() -> Result<T, DbError>) -> Result<T, DbError> {
    exec(c, "BEGIN")?;
    let done = body().and_then(|value| exec(c, "COMMIT").map(|()| value));
    if done.is_err() && !c.is_autocommit() {
        let _ = exec(c, "ROLLBACK");
    }
    done
}

/// `statement.run(...)` whose count is not read.
fn execute(c: &Connection, sql: &str, params: &[Value]) -> Result<(), DbError> {
    run(c, sql, params).map(|_| ())
}

/// The column of a row.
fn column(row: &Object, name: &str) -> Value {
    row.get(name).cloned().unwrap_or(Value::Undefined)
}

/// The text of a column.
fn text_of(row: &Object, name: &str) -> String {
    row.get(name)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}
