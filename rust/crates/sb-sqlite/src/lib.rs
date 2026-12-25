//! SQLite as the app uses it: one thread that owns every connection, better-sqlite3's way of
//! opening, binding and failing, the pragma profiles of `memory/unified/sqlite-pragmas.ts` and
//! the maintenance lock of `core/database-backup.ts`.

mod code_names;
mod error;
mod maintenance;
mod observe;
mod open;
mod pragmas;
mod query;
mod thread;

pub use error::DbError;
pub use maintenance::{
    MAINTENANCE_LOCK_FILE, MaintenanceExclusion, acquire_maintenance_exclusion,
    assert_no_maintenance_exclusion, current_strada_home, make_dirs,
};
pub use observe::on_statement;
pub use open::{open_backup_destination, open_database, open_existing_database};
pub use pragmas::{SqliteProfile, configure_sqlite_pragmas, validate_and_repair_sqlite};
pub use query::{Param, all, check, exec, get, pragma, run, run_bound, run_named};
pub use rusqlite::Connection;
pub use thread::{Conns, Db, Handle};
