//! `vault/sqlite-vault-store.ts`: the vault's SQLite index.

mod file_chunk_repo;
mod fts_index;
mod note_meta_repo;
mod reindex_unit_of_work;
mod schema_migrations;
mod symbol_graph_repo;
mod vector_map_repo;

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use sb_js::json::{Object, Value};
use sb_sqlite::{Connection, Db, DbError, Handle};

use super::error::VaultError;

pub use fts_index::{SearchHit, fts_text};
pub use reindex_unit_of_work::ReindexInput;
pub use symbol_graph_repo::unresolved_tail_name;
pub use vector_map_repo::Reconciled;

/// The statements the original keeps, in the order it prepares them: a method finds its
/// statement only if `migrate` got that far.
#[derive(Clone, Copy)]
enum Stmt {
    UpsertFile,
    GetFile,
    ListFilesAll,
    DeleteFts,
    DeleteChunksByPath,
    DeleteFile,
    UpsertChunk,
    DeleteFtsById,
    InsertFts,
    GetChunk,
    ChunkCount,
    SearchFts,
    UpsertSymbol,
    ListSymbolsByPath,
    FindSymbolsByName,
    DeleteSymbolsByPath,
    UpsertEdge,
    FindCallers,
    ListEdgesAll,
    DeleteEdgesByPath,
    SymbolNamesByPath,
    SymbolIdsNamed,
    LinkEdgesByName,
    UnlinkEdgesByName,
    UpsertWikilink,
    UpsertWikilinkResolved,
    ListWikilinksAll,
    ListWikilinksTo,
    DeleteWikilink,
    DeleteWikilinksFromNote,
    UpsertEmbedding,
    ListHnswIdsForPath,
    UpsertFrontmatter,
    DeleteFrontmatterByPath,
    ListFrontmatterByPath,
    UpsertTag,
    DeleteTagsByPath,
    ListTagsByPath,
    FindPathsByTag,
}

/// The connection and how many statements are prepared, as a job on the database thread sees
/// them.
struct Session<'a> {
    connection: &'a Connection,
    prepared: &'a AtomicUsize,
}

/// `this._stmtX!.<method>`: the text of a statement that is prepared.
fn prepared_sql(
    prepared: &AtomicUsize,
    which: Stmt,
    method: &str,
) -> Result<&'static str, DbError> {
    if (which as usize) < prepared.load(Ordering::Relaxed) {
        Ok(schema_migrations::sql(which))
    } else {
        Err(DbError::Type(format!(
            "Cannot read properties of null (reading '{method}')"
        )))
    }
}

impl Session<'_> {
    fn stmt(&self, which: Stmt, method: &str) -> Result<&'static str, DbError> {
        prepared_sql(self.prepared, which, method)
    }

    fn run(&self, which: Stmt, params: &[Value]) -> Result<usize, DbError> {
        sb_sqlite::run(self.connection, self.stmt(which, "run")?, params)
    }

    fn run_named(&self, which: Stmt, params: &Object) -> Result<usize, DbError> {
        sb_sqlite::run_named(self.connection, self.stmt(which, "run")?, params)
    }

    fn get(&self, which: Stmt, params: &[Value]) -> Result<Option<Object>, DbError> {
        sb_sqlite::get(self.connection, self.stmt(which, "get")?, params)
    }

    fn all(&self, which: Stmt, params: &[Value]) -> Result<Vec<Object>, DbError> {
        sb_sqlite::all(self.connection, self.stmt(which, "all")?, params)
    }

    /// `db.transaction(body)()`.
    fn transaction<T>(&self, body: impl FnOnce() -> Result<T, DbError>) -> Result<T, DbError> {
        sb_sqlite::exec(self.connection, "BEGIN")?;
        let outcome = body().and_then(|value| {
            sb_sqlite::exec(self.connection, "COMMIT")?;
            Ok(value)
        });
        // SQLite ends the transaction by itself on some errors.
        if outcome.is_err() && !self.connection.is_autocommit() {
            sb_sqlite::exec(self.connection, "ROLLBACK")?;
        }
        outcome
    }
}

/// A column as the original reads it: the columns are typed, so the other shapes are not there.
fn text(row: &Object, column: &str) -> String {
    match row.get(column) {
        Some(Value::String(s)) => s.to_string_lossy(),
        Some(Value::Number(n)) => sb_js::number::number_to_string(*n),
        _ => String::new(),
    }
}

fn optional_text(row: &Object, column: &str) -> Option<String> {
    match row.get(column) {
        None | Some(Value::Null) => None,
        _ => Some(text(row, column)),
    }
}

fn number(row: &Object, column: &str) -> f64 {
    row.get(column)
        .and_then(Value::as_number)
        .unwrap_or(f64::NAN)
}

fn object<const N: usize>(members: [(&str, Value); N]) -> Object {
    let mut out = Object::new();
    for (key, value) in members {
        out.insert(key, value);
    }
    out
}

/// `SqliteVaultStore`. Its calls block on the database thread and are no yield points.
pub struct SqliteVaultStore {
    db: Db,
    handle: Handle,
    prepared: Arc<AtomicUsize>,
    closed: Cell<bool>,
}

impl SqliteVaultStore {
    /// `new SqliteVaultStore(dbPath)`.
    pub fn new(db: &Db, db_path: &str) -> Result<Self, VaultError> {
        let handle = db.open(db_path)?;
        db.with(&handle, |c| {
            sb_sqlite::pragma(c, "journal_mode = WAL")?;
            sb_sqlite::pragma(c, "foreign_keys = ON")?;
            Ok(())
        })?;
        Ok(Self {
            db: db.clone(),
            handle,
            prepared: Arc::new(AtomicUsize::new(0)),
            closed: Cell::new(false),
        })
    }

    /// `this._stmtX!.<method>` outside a transaction: the statement is looked up before the
    /// connection is, so a store that was closed before `migrate` complains of the statement.
    fn require(&self, which: Stmt, method: &str) -> Result<&Self, VaultError> {
        prepared_sql(&self.prepared, which, method)?;
        Ok(self)
    }

    /// Runs `job` with the connection on the database thread.
    fn with<R: Send + 'static>(
        &self,
        job: impl FnOnce(&Session<'_>) -> Result<R, DbError> + Send + 'static,
    ) -> Result<R, VaultError> {
        let prepared = self.prepared.clone();
        Ok(self.db.with(&self.handle, move |connection| {
            job(&Session {
                connection,
                prepared: &prepared,
            })
        })?)
    }

    /// Closing twice does nothing.
    pub fn close(&self) -> Result<(), VaultError> {
        if !self.closed.replace(true) {
            self.db.close(&self.handle)?;
        }
        Ok(())
    }
}
