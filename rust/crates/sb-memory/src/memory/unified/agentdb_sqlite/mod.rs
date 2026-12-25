//! `memory/unified/agentdb-sqlite.ts`: the SQLite persistence of the AgentDB store.

mod entry_map;
mod row;

use std::cell::{Cell, RefCell};
use std::future::{Ready, ready};

use sb_log::log;
use sb_sqlite::{
    Connection, Db, DbError, Handle, Param, SqliteProfile, assert_no_maintenance_exclusion,
    configure_sqlite_pragmas, current_strada_home, validate_and_repair_sqlite,
};

use sb_js::json::Value;

pub use entry_map::{EntryMap, EntryRef, SharedEntries, entry_ref};
pub use row::{
    EntryRow, RowError, blob_of, buffer_to_embedding, default_provenance, embedding_to_buffer,
    entry_from_row, entry_row,
};
pub(crate) use row::{
    average_score, embedding_of, has_tier, importance_score, kept, numeric, provenance_of,
    restored_entry, same_provenance, truthy,
};

pub const MEMORY_SCHEMA_SQL: &str = include_str!("schema.sql");

/// The statements `prepareSqliteStatements` caches, in its order, and their text.
const STATEMENTS: &[(&str, &str)] = &[
    (
        "upsertMemory",
        "
        INSERT INTO memories (id, key, value, metadata, embedding, created_at, updated_at)
        VALUES (?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(id) DO UPDATE SET
          value = excluded.value,
          metadata = excluded.metadata,
          embedding = excluded.embedding,
          updated_at = excluded.updated_at
      ",
    ),
    (
        "upsertDecayState",
        "
        INSERT INTO memory_decay (id, importance_score, decayed_at)
        VALUES (?, ?, ?)
        ON CONFLICT(id) DO UPDATE SET
          importance_score = excluded.importance_score,
          decayed_at = excluded.decayed_at
      ",
    ),
    // Rows consolidation soft-deleted stay on disk for undo, but must not come back on load
    // next to their summary.
    (
        "getAllMemories",
        "
        SELECT m.*, d.importance_score AS decay_score, d.decayed_at AS decay_at
        FROM memories m LEFT JOIN memory_decay d ON d.id = m.id
        WHERE m.consolidated_into IS NULL ORDER BY m.created_at DESC
      ",
    ),
    ("deleteMemory", "DELETE FROM memories WHERE id = ?"),
    (
        "getMigrationMarker",
        "SELECT key FROM migration_markers WHERE key = ?",
    ),
    (
        "setMigrationMarker",
        "INSERT OR REPLACE INTO migration_markers (key, completed_at, metadata) VALUES (?, ?, ?)",
    ),
];

/// What the helpers need of a store.
pub struct AgentDbSqliteContext {
    pub db_path: String,
    /// The database thread.
    pub db: Db,
    pub sqlite_db: RefCell<Option<Handle>>,
    pub sqlite_init_failed: Cell<bool>,
    /// memory.db failed integrity_check and REINDEX did not repair it.
    pub sqlite_integrity_failed: Cell<Option<bool>>,
    /// memory.db could not be opened and the store runs on an in-memory database.
    pub sqlite_volatile: Cell<Option<bool>>,
    /// The names of the prepared statements.
    pub sqlite_statements: RefCell<Vec<&'static str>>,
    pub entries: SharedEntries,
}

/// `String(error)`.
pub(crate) fn thrown(name: &str, message: &str) -> String {
    if message.is_empty() {
        name.to_owned()
    } else {
        format!("{name}: {message}")
    }
}

pub(crate) fn db_thrown(error: &DbError) -> String {
    thrown(error.name(), error.message())
}

/// `database.transaction(f)()`: a savepoint inside a transaction, rolled back when `work` or
/// the commit fails.
pub(crate) fn transaction<T>(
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

/// Runs the upsert statement with a row's arguments.
pub(crate) fn run_upsert(
    connection: &Connection,
    sql: &str,
    row: &EntryRow,
) -> Result<usize, DbError> {
    let [id, kind, value, metadata] = &row.params;
    let created_at = Value::Number(row.created_at);
    let updated_at = Value::Number(row.updated_at);
    let embedding = match &row.embedding {
        Some(bytes) => Param::Blob(bytes),
        None => Param::Value(&Value::Null),
    };
    sb_sqlite::run_bound(
        connection,
        sql,
        &[
            Param::Value(id),
            Param::Value(kind),
            Param::Value(value),
            Param::Value(metadata),
            embedding,
            Param::Value(&created_at),
            Param::Value(&updated_at),
        ],
    )
}

impl AgentDbSqliteContext {
    pub fn new(db: Db, db_path: impl Into<String>) -> Self {
        AgentDbSqliteContext {
            db_path: db_path.into(),
            db,
            sqlite_db: RefCell::new(None),
            sqlite_init_failed: Cell::new(false),
            sqlite_integrity_failed: Cell::new(None),
            sqlite_volatile: Cell::new(None),
            sqlite_statements: RefCell::new(Vec::new()),
            entries: SharedEntries::default(),
        }
    }

    /// The open connection, if any.
    pub fn connection(&self) -> Option<Handle> {
        self.sqlite_db.borrow().clone()
    }

    /// The connection and the text of the prepared statement `name`, when both are there.
    pub fn statement(&self, name: &str) -> Option<(Handle, &'static str)> {
        let handle = self.connection()?;
        if !self.sqlite_statements.borrow().contains(&name) {
            return None;
        }
        let (_, sql) = STATEMENTS.iter().find(|(n, _)| *n == name)?;
        Some((handle, sql))
    }
}

/// Makes sure the consolidation soft-delete columns exist before a statement reads them.
pub fn ensure_consolidation_columns(connection: &Connection) -> Result<(), DbError> {
    let columns: Vec<String> = sb_sqlite::all(connection, "PRAGMA table_info(memories)", &[])?
        .iter()
        .filter_map(|c| c.get("name")?.as_str().map(|s| s.to_string_lossy()))
        .collect();
    if !columns.iter().any(|c| c == "consolidated_into") {
        sb_sqlite::exec(
            connection,
            "ALTER TABLE memories ADD COLUMN consolidated_into TEXT",
        )?;
    }
    if !columns.iter().any(|c| c == "consolidated_at") {
        sb_sqlite::exec(
            connection,
            "ALTER TABLE memories ADD COLUMN consolidated_at INTEGER",
        )?;
    }
    Ok(())
}

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static FAILING_OPENS: Cell<u32> = const { Cell::new(0) };
}

/// The next `count` opens on this thread fail, as a driver that cannot construct would.
#[cfg(any(test, feature = "test-hooks"))]
pub fn fail_next_opens(count: u32) {
    FAILING_OPENS.set(count);
}

fn open_at(ctx: &AgentDbSqliteContext, path: &str, home: &str, file: bool) -> Result<(), DbError> {
    #[cfg(any(test, feature = "test-hooks"))]
    if FAILING_OPENS.get() > 0 {
        FAILING_OPENS.set(FAILING_OPENS.get() - 1);
        return Err(DbError::Error("open failed".to_owned()));
    }
    let handle = ctx.db.open(path)?;
    *ctx.sqlite_db.borrow_mut() = Some(handle.clone());
    if file {
        ctx.sqlite_volatile.set(Some(false));
        let integrity_ok = ctx.db.with(&handle, |c| {
            Ok(validate_and_repair_sqlite(c, SqliteProfile::Memory))
        })?;
        ctx.sqlite_integrity_failed.set(Some(!integrity_ok));
        if !integrity_ok {
            log!(
                Warn,
                "[AgentDBMemory] memory.db failed integrity_check and REINDEX did not repair it — continuing on the damaged file; rows may be unreadable and the store reports unhealthy",
                "path" => path
            );
        }
    }
    let name = path.to_owned();
    let home = home.to_owned();
    ctx.db.with(&handle, move |c| {
        configure_sqlite_pragmas(c, &name, SqliteProfile::Memory, &home)?;
        sb_sqlite::exec(c, MEMORY_SCHEMA_SQL)?;
        ensure_consolidation_columns(c)
    })?;
    prepare_sqlite_statements(ctx)
}

/// Opens the database, creates the schema and prepares the statements; on failure an in-memory
/// database stands in. Fails only when a restore holds the maintenance exclusion.
pub fn init_sqlite(ctx: &AgentDbSqliteContext) -> Result<(), DbError> {
    let sqlite_path = sb_js::path::join(&[&ctx.db_path, "memory.db"]);
    let home = current_strada_home();
    assert_no_maintenance_exclusion(&home, &format!("open {sqlite_path}"))?;
    match open_at(ctx, &sqlite_path, &home, true) {
        Ok(()) => log!(
            Info,
            "[AgentDBMemory] SQLite persistence initialized",
            "path" => sqlite_path.as_str()
        ),
        Err(error) => {
            log!(
                Warn,
                "[AgentDBMemory] File-based SQLite failed, attempting in-memory fallback",
                "error" => db_thrown(&error)
            );
            // The fallback replaces the connection; close the file one first.
            close_sqlite(ctx);
            match open_at(ctx, ":memory:", &home, false) {
                Ok(()) => {
                    ctx.sqlite_volatile.set(Some(true));
                    log!(
                        Warn,
                        "[AgentDBMemory] Running with in-memory SQLite fallback — data will not survive restarts"
                    );
                }
                Err(fallback) => {
                    log!(
                        Error,
                        "[AgentDBMemory] In-memory SQLite fallback also failed",
                        "error" => db_thrown(&fallback)
                    );
                    close_sqlite(ctx);
                    ctx.sqlite_init_failed.set(true);
                }
            }
        }
    }
    Ok(())
}

/// Prepares the statements in order; the ones before a failure stay.
pub fn prepare_sqlite_statements(ctx: &AgentDbSqliteContext) -> Result<(), DbError> {
    let Some(handle) = ctx.connection() else {
        return Err(DbError::Type(
            "Cannot read properties of null (reading 'prepare')".to_owned(),
        ));
    };
    for (name, sql) in STATEMENTS {
        ctx.db.with(&handle, move |c| sb_sqlite::check(c, sql))?;
        let mut statements = ctx.sqlite_statements.borrow_mut();
        if !statements.contains(name) {
            statements.push(name);
        }
    }
    Ok(())
}

/// Closes the database and forgets the prepared statements.
pub fn close_sqlite(ctx: &AgentDbSqliteContext) {
    ctx.sqlite_statements.borrow_mut().clear();
    let handle = ctx.sqlite_db.borrow_mut().take();
    if let Some(handle) = handle
        && let Err(error) = ctx.db.close(&handle)
    {
        log!(Error, "[AgentDBMemory] SQLite close error", "error" => db_thrown(&error));
    }
}

/// Serializes an entry and runs the upsert statement.
pub fn upsert_entry_row(
    ctx: &AgentDbSqliteContext,
    handle: &Handle,
    sql: &'static str,
    entry: &sb_contracts::memory::unified::unified_memory_interface::UnifiedMemoryEntry,
) -> Result<(), DbError> {
    let row = entry_row(entry).map_err(|e| DbError::Error(e.message))?;
    ctx.db
        .with(handle, move |c| run_upsert(c, sql, &row).map(drop))
}

/// Persists one entry. The failure is logged and passed on.
pub fn persist_entry(ctx: &AgentDbSqliteContext, entry: &EntryRef) -> Result<(), DbError> {
    let Some((handle, sql)) = ctx.statement("upsertMemory") else {
        return Ok(());
    };
    upsert_entry_row(ctx, &handle, sql, &entry.borrow()).inspect_err(|error| {
        log!(
            Error,
            "[AgentDBMemory] Failed to persist entry",
            "id" => entry.borrow().base.id.as_str(),
            "error" => db_thrown(error)
        );
    })
}

/// Writes the decayed score and time of the entries to `memory_decay`, in one transaction.
pub fn persist_decayed_entries(ctx: &AgentDbSqliteContext, entry_ids: &[String]) {
    let Some((handle, sql)) = ctx.statement("upsertDecayState") else {
        return;
    };
    let entries = ctx.entries.borrow();
    let rows: Vec<[Value; 3]> = entry_ids
        .iter()
        .filter_map(|id| {
            let entry = entries.get(id)?;
            let entry = entry.borrow();
            let at = entry.state.decayed_at?;
            Some([
                Value::from(id.as_str()),
                kept(&entry, "importanceScore")
                    .cloned()
                    .unwrap_or(Value::Number(entry.state.importance_score)),
                Value::Number(at),
            ])
        })
        .collect();
    drop(entries);
    let written = ctx.db.with(&handle, move |c| {
        transaction(c, || {
            for row in &rows {
                sb_sqlite::run(c, sql, row)?;
            }
            Ok(())
        })
    });
    if let Err(error) = written {
        log!(
            Error,
            "[AgentDBMemory] Failed to persist decayed entries",
            "error" => db_thrown(&error)
        );
    }
}

/// Removes one entry's row.
pub fn remove_persisted_entry(ctx: &AgentDbSqliteContext, id: &str) {
    let Some((handle, sql)) = ctx.statement("deleteMemory") else {
        return;
    };
    let params = [Value::from(id)];
    let removed = ctx
        .db
        .with(&handle, move |c| sb_sqlite::run(c, sql, &params).map(drop));
    if let Err(error) = removed {
        log!(
            Error,
            "[AgentDBMemory] Failed to remove persisted entry",
            "id" => id,
            "error" => db_thrown(&error)
        );
    }
}

/// Loads the rows into the entries map without indexing them, for a rebuild.
pub fn load_entries_without_hnsw(ctx: &AgentDbSqliteContext) -> Ready<()> {
    let Some((handle, sql)) = ctx.statement("getAllMemories") else {
        return ready(());
    };
    match ctx.db.with(&handle, move |c| sb_sqlite::all(c, sql, &[])) {
        Ok(rows) => {
            for row in &rows {
                // Corrupted rows are skipped.
                if let Ok(entry) = entry_from_row(row) {
                    let id = entry.base.id.clone();
                    ctx.entries.borrow_mut().set(&id, entry_ref(entry));
                }
            }
        }
        Err(error) => log!(
            Error,
            "[AgentDBMemory] Failed to load entries for rebuild",
            "error" => db_thrown(&error)
        ),
    }
    ready(())
}

/// Saves every entry in one transaction.
pub fn save_all_entries(ctx: &AgentDbSqliteContext) {
    let Some((handle, sql)) = ctx.statement("upsertMemory") else {
        return;
    };
    let entries = ctx.entries.borrow().values();
    let count = entries.len();
    let rows: Result<Vec<EntryRow>, _> = entries.iter().map(|e| entry_row(&e.borrow())).collect();
    let saved = rows
        .map_err(|e| DbError::Error(e.message))
        .and_then(|rows| {
            ctx.db.with(&handle, move |c| {
                transaction(c, || {
                    for row in &rows {
                        run_upsert(c, sql, row)?;
                    }
                    Ok(())
                })
            })
        });
    match saved {
        Ok(()) => log!(
            Info,
            "[AgentDBMemory] Saved all entries to SQLite",
            "count" => count as f64
        ),
        Err(error) => log!(
            Error,
            "[AgentDBMemory] Failed to save entries to SQLite",
            "error" => db_thrown(&error)
        ),
    }
}
