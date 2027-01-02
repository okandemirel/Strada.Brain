//! The programs the backup and restore scripts run, as hidden commands of the native program:
//! `node dist/core/database-backup.js`, `node scripts/restore.mjs` and
//! `node dist/core/backup-roots.js`. Each takes the original's arguments, writes its lines to
//! the same streams and leaves with its exit code, whatever `STRADA_ENGINE` is. The first two
//! load no `.env`; the third loads the one the configuration loads.

use std::io::Write;

use sb_backup::restore::run_restore_cli;
use sb_backup::run::run_backup_cli;
use sb_backup::{Emit, Stream};
use sb_log::runtime_paths;
use sb_sqlite::Db;

use crate::core::backup_roots::run_backup_roots_cli;

pub const DATABASE_BACKUP: &str = "__database-backup";
pub const RESTORE: &str = "__restore";
pub const BACKUP_ROOTS: &str = "__backup-roots";

/// Whether `name` is one of these commands.
pub fn is_data_command(name: &str) -> bool {
    [DATABASE_BACKUP, RESTORE, BACKUP_ROOTS].contains(&name)
}

/// Runs `command`, one of the three, and returns its exit code.
pub fn run(
    command: &str,
    argv: &[String],
    install_root: &str,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    if command == BACKUP_ROOTS {
        // Loading the configuration asks for it, before the arguments are looked at.
        let cwd = match runtime_paths::node_cwd() {
            Ok(cwd) => cwd,
            Err(message) => {
                let _ = writeln!(err, "{message}");
                return 1;
            }
        };
        let module_dir = sb_js::path::join(&[install_root, "dist", "core"]);
        let env = runtime_paths::process_env();
        return run_backup_roots_cli(argv, env, &module_dir, &cwd, out, err);
    }
    let db = match Db::spawn() {
        Ok(db) => db,
        Err(error) => {
            let _ = writeln!(err, "{error}");
            return 1;
        }
    };
    // A stream that is gone takes nothing.
    let mut emit = |stream: Stream, text: &str| {
        let to: &mut dyn Write = match stream {
            Stream::Out => &mut *out,
            Stream::Err => &mut *err,
        };
        let _ = to.write_all(text.as_bytes()).and_then(|()| to.flush());
    };
    let emit: &mut Emit<'_> = &mut emit;
    let code = if command == DATABASE_BACKUP {
        run_backup_cli(&db, argv, emit)
    } else {
        // What the `using` line names: this program, where the original names its module.
        let source = std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        run_restore_cli(&db, argv, &source, emit)
    };
    u8::try_from(code).unwrap_or(1)
}
