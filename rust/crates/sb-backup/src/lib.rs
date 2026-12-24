//! Database backup and restore: `core/database-backup.ts` and `scripts/restore.mjs`. Every
//! database is copied with SQLite's online backup API, filed under its root and recorded in a
//! manifest; a restore stages every replacement before it moves a live file, and keeps an undo
//! log while it does.
//!
//! POSIX only, as `sb_js::path` is.
#![cfg(unix)]

pub mod fs_safety;
pub mod inventory;
pub mod manifest;
pub mod restore;
pub mod run;
pub mod sqlite_copy;

/// Every failure here is an error of SQLite, of the file system or a plain `Error`, and its
/// text is the original's.
pub use sb_sqlite::DbError as Error;

/// Which of the process's two output streams a command line writes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Out,
    Err,
}

/// Where a command line writes, in the order it writes.
pub type Emit<'a> = dyn FnMut(Stream, &str) + 'a;
