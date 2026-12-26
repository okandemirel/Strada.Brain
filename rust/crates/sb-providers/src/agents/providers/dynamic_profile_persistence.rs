//! `agents/providers/dynamic-profile-persistence.ts`: the SQLite store of the learned
//! behavioral profiles. One row per (key, dimension); each save replaces the whole table.

use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_js::number::to_number;
use sb_js::{DepthGuard, template_string};
use sb_rt::Task;
use sb_sqlite::{Connection, Db, DbError, Handle, SqliteProfile};

use super::dynamic_behavioral_profiles::{ProfileAccumulatorRow, ProfilePersist};
use super::js_value::max;

const CREATE_TABLE: &str = "
      CREATE TABLE IF NOT EXISTS dynamic_behavioral_profiles (
        key TEXT NOT NULL,
        dimension TEXT NOT NULL,
        ema REAL NOT NULL,
        samples REAL NOT NULL,
        updated_at INTEGER NOT NULL,
        observations INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (key, dimension)
      );
    ";

const SELECT: &str = "SELECT key, dimension, ema, samples, updated_at, observations FROM dynamic_behavioral_profiles";

const INSERT: &str = "INSERT OR REPLACE INTO dynamic_behavioral_profiles (key, dimension, ema, samples, updated_at, observations) VALUES (?, ?, ?, ?, ?, ?)";

/// What a database call threw.
pub(crate) fn db_error(error: DbError) -> AppError {
    let mut thrown = AppError::new(error.message());
    thrown.name = error.name().to_owned();
    thrown.code = error.code().map(str::to_owned);
    thrown
}

fn prepare_schema(connection: &Connection) -> Result<(), DbError> {
    sb_sqlite::exec(connection, CREATE_TABLE)?;
    // A database made before the count column existed gets it added in place.
    let columns = sb_sqlite::all(
        connection,
        "PRAGMA table_info(dynamic_behavioral_profiles)",
        &[],
    )?;
    let has = columns
        .iter()
        .any(|c| c.get("name") == Some(&Value::from("observations")));
    if !has {
        sb_sqlite::exec(
            connection,
            "ALTER TABLE dynamic_behavioral_profiles ADD COLUMN observations INTEGER NOT NULL DEFAULT 0",
        )?;
    }
    Ok(())
}

fn text(row: &Object, column: &str) -> String {
    row.get(column).map_or_else(String::new, |v| {
        template_string(v, &mut DepthGuard::new(8)).unwrap_or_default()
    })
}

/// The column is not checked: what is no number counts as what `Number` makes of it.
fn number(row: &Object, column: &str) -> f64 {
    match row.get(column) {
        Some(Value::Number(n)) => *n,
        Some(Value::Null) | None => 0.0,
        Some(_) => to_number(&text(row, column)),
    }
}

fn replace_all(connection: &Connection, rows: &[ProfileAccumulatorRow]) -> Result<(), DbError> {
    sb_sqlite::check(connection, INSERT)?;
    sb_sqlite::exec(connection, "BEGIN")?;
    let done = (|| {
        sb_sqlite::exec(connection, "DELETE FROM dynamic_behavioral_profiles")?;
        for row in rows {
            let observations = max(0.0, row.observations.unwrap_or(0.0).floor());
            sb_sqlite::run(
                connection,
                INSERT,
                &[
                    Value::from(row.key.as_str()),
                    Value::from(row.dimension.as_str()),
                    Value::Number(row.ema),
                    Value::Number(row.samples),
                    Value::Number(row.updated_at),
                    Value::Number(observations),
                ],
            )?;
        }
        sb_sqlite::exec(connection, "COMMIT")
    })();
    if done.is_err() && !connection.is_autocommit() {
        sb_sqlite::exec(connection, "ROLLBACK")?;
    }
    done
}

pub struct SqliteDynamicProfilePersistence {
    db: Db,
    connection: Handle,
}

impl SqliteDynamicProfilePersistence {
    pub fn new(db: Db, db_file_path: &str) -> Result<Self, AppError> {
        sb_sqlite::make_dirs(&sb_js::path::dirname(db_file_path)).map_err(db_error)?;
        let connection = db.open(db_file_path).map_err(db_error)?;
        let name = sb_js::trim(db_file_path).to_owned();
        let home = sb_sqlite::current_strada_home();
        db.with(&connection, move |c| {
            sb_sqlite::configure_sqlite_pragmas(c, &name, SqliteProfile::Balanced, &home)?;
            prepare_schema(c)
        })
        .map_err(db_error)?;
        Ok(Self { db, connection })
    }

    pub fn close(&self) {
        // Already closed: ignored.
        let _ = self.db.close(&self.connection);
    }
}

/// The calls are synchronous in the original: the work is done at the call.
fn ready<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

impl ProfilePersist for SqliteDynamicProfilePersistence {
    fn load(&self) -> Task<Result<Vec<ProfileAccumulatorRow>, AppError>> {
        let rows = self
            .db
            .with(&self.connection, |c| sb_sqlite::all(c, SELECT, &[]))
            .map_err(db_error);
        ready(rows.map(|rows| {
            rows.iter()
                .map(|row| ProfileAccumulatorRow {
                    key: text(row, "key"),
                    dimension: text(row, "dimension"),
                    ema: number(row, "ema"),
                    samples: number(row, "samples"),
                    updated_at: number(row, "updated_at"),
                    observations: Some(number(row, "observations")),
                })
                .collect()
        }))
    }

    fn save(&self, rows: Vec<ProfileAccumulatorRow>) -> Task<Result<(), AppError>> {
        ready(
            self.db
                .with(&self.connection, move |c| replace_all(c, &rows))
                .map_err(db_error),
        )
    }
}
