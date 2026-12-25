//! `learning/storage/migrations/index.ts`: named, forward-only migrations of `learning.db`,
//! with a backup before they are applied.

#[path = "001_cross_session_provenance.rs"]
pub mod cross_session_provenance_001;

use std::collections::HashSet;
use std::path::Path;

use sb_js::date::to_iso_string;
use sb_js::json::Value;
use sb_js::number::parse_int;
use sb_rt::date_now;
use sb_sqlite::{Connection, Db, DbError, Handle};

/// `toISOString()` of the clock's time, which is always in range.
fn rows_text(iso: Option<String>) -> Value {
    iso.unwrap_or_default().into()
}

/// What a migration does; it gets the connection and the clock's time.
pub type Up = Box<dyn FnOnce(&Connection, f64) -> Result<(), DbError> + Send>;

/// A named migration. `up` runs on the database thread.
pub struct Migration {
    pub name: String,
    pub up: Up,
}

/// The names of what ran and of what had run before.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MigrationResult {
    pub applied: Vec<String>,
    pub skipped: Vec<String>,
}

pub struct MigrationRunner {
    db: Db,
    handle: Handle,
    db_path: String,
}

impl MigrationRunner {
    pub fn new(db: Db, handle: Handle, db_path: impl Into<String>) -> Self {
        MigrationRunner {
            db,
            handle,
            db_path: db_path.into(),
        }
    }

    fn with<R: Send + 'static>(
        &self,
        job: impl FnOnce(&Connection) -> Result<R, DbError> + Send + 'static,
    ) -> Result<R, DbError> {
        self.db.with(&self.handle, job)
    }

    /// Runs the migrations that have not run, after a backup when there are any.
    pub fn run(&self, migrations: Vec<Migration>) -> Result<MigrationResult, DbError> {
        self.with(|c| {
            sb_sqlite::exec(
                c,
                "CREATE TABLE IF NOT EXISTS migrations (name TEXT PRIMARY KEY, applied_at TEXT NOT NULL)",
            )
        })?;
        let applied_set: HashSet<String> = self
            .with(|c| sb_sqlite::all(c, "SELECT name FROM migrations", &[]))?
            .iter()
            .filter_map(|row| row.get("name").and_then(Value::as_str))
            .map(|name| name.to_string_lossy())
            .collect();
        let mut result = MigrationResult::default();
        let mut unapplied = Vec::new();
        for migration in migrations {
            if applied_set.contains(&migration.name) {
                result.skipped.push(migration.name);
            } else {
                unapplied.push(migration);
            }
        }
        if unapplied.is_empty() {
            return Ok(result);
        }
        self.backup()?;

        const INSERT: &str = "INSERT INTO migrations (name, applied_at) VALUES (?, ?)";
        self.with(|c| sb_sqlite::check(c, INSERT))?;
        for Migration { name, up } in unapplied {
            let now = date_now();
            self.with(move |c| up(c, now))?;
            let values: [Value; 2] = [name.as_str().into(), rows_text(to_iso_string(date_now()))];
            self.with(move |c| sb_sqlite::run(c, INSERT, &values))?;
            result.applied.push(name);
        }
        self.cleanup_backups();
        Ok(result)
    }

    fn file_backed(&self) -> bool {
        self.db_path != ":memory:" && Path::new(&self.db_path).exists()
    }

    /// A copy made through the open connection, so that what is in the write-ahead log is in
    /// it.
    fn backup(&self) -> Result<(), DbError> {
        if !self.file_backed() {
            return Ok(());
        }
        let path: Value = format!(
            "{}.bak-{}",
            self.db_path,
            sb_js::number::number_to_string(date_now())
        )
        .into();
        self.with(move |c| sb_sqlite::run(c, "VACUUM INTO ?", &[path]))?;
        Ok(())
    }

    /// Keeps the three newest backups.
    fn cleanup_backups(&self) {
        if !self.file_backed() {
            return;
        }
        let dir = sb_js::path::dirname(&self.db_path);
        let base = sb_js::path::basename(&self.db_path);
        let prefix = format!("{base}.bak-");
        let Ok(entries) = sb_js::dir::read_dir_sorted(&dir) else {
            return;
        };
        let mut files: Vec<String> = entries
            .iter()
            .map(|e| e.name.clone())
            .filter(|name| name.starts_with(&prefix))
            .collect();
        let stamp = |name: &String| parse_int(name.split(".bak-").nth(1).unwrap_or("0"), 10);
        sb_js::sort_by(&mut files, |a, b| stamp(b) - stamp(a));
        for file in files.iter().skip(3) {
            // Best effort.
            let _ = std::fs::remove_file(sb_js::path::join(&[&dir, file]));
        }
    }
}
