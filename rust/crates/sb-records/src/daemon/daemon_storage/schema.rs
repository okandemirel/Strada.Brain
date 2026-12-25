//! Opening, the schema and its migrations, and the prepared statements.

use std::collections::HashSet;

use sb_sqlite::{Connection, DbError, SqliteProfile};

use super::wallet_repo::reconcile_budget_owner_key;
use super::{
    DaemonStorage, Result, approval_repo, history_repo, ledger_repo, notification_repo, state_repo,
    text, wallet_repo,
};

// The text of the statements is that of the original: the schema of a fresh file is stored as
// written here.
const DAEMON_SCHEMA_SQL: &str = include_str!("schema.sql");
/// Not in the schema: these name columns an older table only gains in the ALTER migration.
const PROJECT_HISTORY_INDEX_SQL: &str = include_str!("history_index.sql");

/// `database.transaction(f)` with the given `BEGIN`: a savepoint inside a transaction, rolled
/// back when `work` or the commit fails.
pub(super) fn transaction<T, E: From<DbError>>(
    exec: impl Fn(&'static str) -> std::result::Result<(), DbError>,
    in_transaction: impl Fn() -> bool,
    begin: &'static str,
    work: impl FnOnce() -> std::result::Result<T, E>,
) -> std::result::Result<T, E> {
    let nested = in_transaction();
    let (before, after, undo) = if nested {
        (
            "SAVEPOINT `\t_bs3.\t`",
            "RELEASE `\t_bs3.\t`",
            "ROLLBACK TO `\t_bs3.\t`",
        )
    } else {
        (begin, "COMMIT", "ROLLBACK")
    };
    exec(before)?;
    let outcome = work().and_then(|value| {
        exec(after)?;
        Ok(value)
    });
    if outcome.is_err() && in_transaction() {
        exec(undo)?;
        if nested {
            exec(after)?;
        }
    }
    outcome
}

/// [`transaction`] on the database thread.
pub(super) fn transaction_on<T>(
    connection: &Connection,
    begin: &'static str,
    work: impl FnOnce() -> std::result::Result<T, DbError>,
) -> std::result::Result<T, DbError> {
    transaction(
        |sql| sb_sqlite::exec(connection, sql),
        || !connection.is_autocommit(),
        begin,
        work,
    )
}

pub(super) fn columns_of(
    connection: &Connection,
    table: &str,
) -> std::result::Result<HashSet<String>, DbError> {
    Ok(
        sb_sqlite::pragma(connection, &format!("table_info({table})"))?
            .iter()
            .map(|column| text(column, "name"))
            .collect(),
    )
}

fn add_column(
    connection: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> std::result::Result<(), DbError> {
    if columns_of(connection, table)?.contains(column) {
        return Ok(());
    }
    sb_sqlite::exec(
        connection,
        &format!("ALTER TABLE {table} ADD COLUMN {definition}"),
    )
}

/// Every budget-schema change, once, under one write lock, so that of two initializers the
/// second finds nothing to do.
fn migrate_budget_schema(connection: &Connection) -> std::result::Result<(), DbError> {
    transaction_on(connection, "BEGIN IMMEDIATE", || {
        for (table, column, definition) in [
            (
                "budget_reservations",
                "owner_generation",
                "owner_generation TEXT DEFAULT NULL",
            ),
            (
                "budget_reservations",
                "reconciled_at",
                "reconciled_at INTEGER DEFAULT NULL",
            ),
            (
                "budget_owners",
                "registered_at",
                "registered_at INTEGER DEFAULT NULL",
            ),
            (
                "budget_owners",
                "owner_host",
                "owner_host TEXT NOT NULL DEFAULT ''",
            ),
            (
                "budget_reservations",
                "owner_host",
                "owner_host TEXT DEFAULT NULL",
            ),
            (
                "budget_owners",
                "registered_seq",
                "registered_seq INTEGER DEFAULT NULL",
            ),
            (
                "budget_reservations",
                "claim_seq",
                "claim_seq INTEGER DEFAULT NULL",
            ),
        ] {
            add_column(connection, table, column, definition)?;
        }
        reconcile_budget_owner_key(connection)
    })
}

/// The schema and the migrations of `initialize`.
fn prepare_database(connection: &Connection) -> std::result::Result<(), DbError> {
    sb_sqlite::exec(connection, DAEMON_SCHEMA_SQL)?;
    // A database from before the notification buffer had owner columns. Any failure of an
    // ALTER is ignored: the column is taken to be there.
    for column in [
        "chat_id TEXT DEFAULT NULL",
        "channel_type TEXT DEFAULT NULL",
    ] {
        let _ = sb_sqlite::exec(
            connection,
            &format!("ALTER TABLE notification_buffer ADD COLUMN {column}"),
        );
    }
    migrate_budget_schema(connection)?;
    for column in [
        "owner_scope TEXT NOT NULL DEFAULT 'unknown'",
        "owner_user_id TEXT",
        "owner_profile_id TEXT",
        "shared_with TEXT",
        "campaign_revision TEXT",
        "commit_sha TEXT",
    ] {
        let _ = sb_sqlite::exec(
            connection,
            &format!("ALTER TABLE project_history ADD COLUMN {column}"),
        );
    }
    sb_sqlite::exec(connection, PROJECT_HISTORY_INDEX_SQL)
}

/// In the order they are prepared. Those before the first that cannot be are usable.
fn statements() -> impl Iterator<Item = (&'static str, &'static str)> {
    ledger_repo::STATEMENTS
        .into_iter()
        .chain(wallet_repo::STATEMENTS)
        .chain(approval_repo::STATEMENTS)
        .chain(state_repo::STATEMENTS)
        .chain(notification_repo::STATEMENTS)
        .chain(history_repo::FIRE_STATEMENTS)
        .chain(state_repo::CONFIG_STATEMENTS)
        .chain(history_repo::PROJECT_STATEMENTS)
}

impl DaemonStorage {
    /// Opens the database and creates and migrates all daemon tables.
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
        self.with(&connection, move |c| {
            sb_sqlite::configure_sqlite_pragmas(c, &name, SqliteProfile::Daemon, &home)?;
            prepare_database(c)
        })?;
        for (name, sql) in statements() {
            self.prepare(&connection, name, sql)?;
        }
        Ok(())
    }

    /// Closes the connection. Closing twice does nothing.
    pub fn close(&self) -> Result<()> {
        let connection = self.connection.borrow().clone();
        if let Some(connection) = connection {
            self.db.close(&connection)?;
            *self.connection.borrow_mut() = None;
        }
        Ok(())
    }
}
