//! `src/core/backup-roots.ts`: where this installation keeps its data, for `scripts/backup.sh`.
//! The native program runs it as `__backup-roots` (`crate::data_commands`).

use std::io::{self, Write};
use std::rc::Rc;

use sb_backup::inventory::{
    MEMORY_DATABASE_DIRECTORIES, MEMORY_DATABASE_FILES, list_runtime_databases,
};
use sb_config::config::config::{Host, load_dotenv_overlay, resolve_memory_db_path};
use sb_js::path;
use sb_log::runtime_paths::{self, Env, Platform, RuntimePathOptions};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupRoots {
    pub memory_root: String,
    pub strada_home: String,
}

/// The roots the runtime would use. Fails when the memory root holds no database.
///
/// `env` is `process.env` with the `.env` already laid under it, `cwd` is `process.cwd()`.
///
/// # Errors
///
/// The message the original throws.
pub fn resolve_backup_roots(env: &Env, module_dir: &str, cwd: &str) -> Result<BackupRoots, String> {
    let paths = runtime_paths::resolve_runtime_paths(&RuntimePathOptions {
        module_dir: Some(module_dir.to_owned()),
        env: Some(env.clone()),
        ..RuntimePathOptions::default()
    });
    let config_root = paths.config_root;
    let home_dir = env
        .get("HOME")
        .cloned()
        .unwrap_or_else(runtime_paths::home_dir);
    let host = Host {
        env: env.clone(),
        cwd: cwd.to_owned(),
        home_dir: home_dir.clone(),
        platform: Platform::current(),
        time_zone: None,
        warnings: Rc::new(|line| {
            let _ = writeln!(io::stderr(), "{line}");
        }),
    };
    let configured = resolve_memory_db_path(
        env.get("MEMORY_DB_PATH").map(String::as_str),
        env,
        &config_root,
        &host,
    )
    .path;
    let memory_root = path::resolve(&[&config_root, &configured], || cwd.to_owned());
    let from = format!(
        "resolved from the config root {config_root}; MEMORY_DB_PATH or STRADA_HOME moves it"
    );
    let is_directory = match std::fs::metadata(&memory_root) {
        Ok(found) => found.is_dir(),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            false
        }
        Err(error) => {
            return Err(format!(
                "{}, stat '{memory_root}'",
                sb_log::node_fs::reason(&error)
            ));
        }
    };
    if !is_directory {
        return Err(format!("Memory root not found at {memory_root} ({from})"));
    }
    let databases = list_runtime_databases(
        &memory_root,
        MEMORY_DATABASE_FILES,
        MEMORY_DATABASE_DIRECTORIES,
    )
    .map_err(|e| e.to_string())?;
    if databases.is_empty() {
        return Err(format!(
            "No database under the memory root {memory_root} ({from})"
        ));
    }
    let launch_cwd = env
        .get("STRADA_LAUNCH_CWD")
        .map(|v| sb_js::trim(v))
        .filter(|v| !v.is_empty())
        .unwrap_or(cwd);
    Ok(BackupRoots {
        memory_root,
        strada_home: runtime_paths::resolve_strada_home(
            env,
            &home_dir,
            launch_cwd,
            Platform::current(),
        ),
    })
}

/// `node dist/core/backup-roots.js`: importing the configuration is what loads the `.env`.
pub fn run_backup_roots_cli(
    argv: &[String],
    mut env: Env,
    module_dir: &str,
    cwd: &str,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    // A stream that is gone takes nothing.
    if let Err(error) = load_dotenv_overlay(&mut env, Some(module_dir.to_owned())) {
        let _ = writeln!(err, "{error}");
        return 1;
    }
    if !argv.is_empty() {
        let _ = writeln!(
            err,
            "usage: backup-roots (takes no arguments; reads the runtime's environment)"
        );
        return 2;
    }
    match resolve_backup_roots(&env, module_dir, cwd) {
        Ok(roots) => {
            // Prefixed: a line anything else prints while loading is not read as a root.
            let _ = writeln!(
                out,
                "memory-root={}\nstrada-home={}",
                roots.memory_root, roots.strada_home
            );
            0
        }
        Err(message) => {
            let _ = writeln!(err, "{message}");
            1
        }
    }
}
