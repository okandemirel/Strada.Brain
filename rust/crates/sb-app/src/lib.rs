//! The part of `src/index.ts`, and of the launcher that starts it, that every command goes
//! through before it runs.

use std::collections::HashMap;

use sb_config::dotenv::{EncryptedVault, check_vault};
use sb_js::trim;
use sb_log::runtime_paths::{self, Env, RuntimePathOptions, RuntimePaths, RuntimePathsError};

pub mod command_io;
pub mod core;
pub mod daemon;
pub mod data_commands;
pub mod environment;
pub mod gateway;
pub mod index;
pub mod learning;
pub mod metrics;
pub mod native;
#[cfg(unix)]
pub mod node_stdio;
pub mod skills;
pub mod storage_world;

/// `shouldRunFromSource` of `source-launcher.mjs`: with no argument, or one of these among
/// them, the launcher tells the app it is a source checkout, unless `STRADA_SOURCE_CHECKOUT`
/// denies it.
const RUNS_FROM_SOURCE: [&str; 16] = [
    "start",
    "cli",
    "setup",
    "doctor",
    "update",
    "version-info",
    "kill",
    "stop",
    "restart",
    "status",
    "--help",
    "-h",
    "--version",
    "-V",
    "--web",
    "--terminal",
];

/// What the launcher adds to the environment of the app it starts, for a command of the install
/// at `install_root`.
pub fn launcher_env(env: &mut Env, install_root: &str, args: &[String], cwd: &str) {
    let launch_cwd = env
        .get("STRADA_LAUNCH_CWD")
        .map(|v| trim(v))
        .filter(|v| !v.is_empty())
        .unwrap_or(cwd)
        .to_owned();
    env.insert("STRADA_LAUNCH_CWD".to_owned(), launch_cwd);
    env.insert("STRADA_INSTALL_ROOT".to_owned(), install_root.to_owned());
    if args.is_empty() || args.iter().any(|a| RUNS_FROM_SOURCE.contains(&a.as_str())) {
        let denied = env
            .get("STRADA_SOURCE_CHECKOUT")
            .is_some_and(|v| matches!(trim(v).to_lowercase().as_str(), "false" | "0" | "no"));
        let flag = if denied { "false" } else { "true" };
        env.insert("STRADA_SOURCE_CHECKOUT".to_owned(), flag.to_owned());
    }
}

fn options(env: &Env) -> RuntimePathOptions {
    RuntimePathOptions {
        env: Some(env.clone()),
        // `os.homedir()` asks `process.env`, where the `.env` may have named it.
        home_dir: env.get("HOME").filter(|_| !cfg!(windows)).cloned(),
        ..RuntimePathOptions::default()
    }
}

/// `dotenv.config({ path })` of `config.ts`: the `.env` fills in what the environment does not
/// define. A file that cannot be read says nothing.
fn overlay_dotenv(env: &mut Env) -> Result<(), EncryptedVault> {
    let path = runtime_paths::resolve_dotenv_path(&options(env));
    check_vault(&path, env.get("DOTENV_KEY").map(String::as_str))?;
    let Ok(bytes) = std::fs::read(path) else {
        return Ok(());
    };
    let Ok(parsed) = sb_config::dotenv::parse(&String::from_utf8_lossy(&bytes)) else {
        return Ok(());
    };
    let mut added = HashMap::new();
    for (key, value) in parsed.iter() {
        if let Some(value) = value.as_str() {
            // `process.env` holds a value up to its first NUL.
            let mut value = value.to_string_lossy();
            if let Some(at) = value.find('\0') {
                value.truncate(at);
            }
            added.insert(key.to_string_lossy(), value);
        }
    }
    for (key, value) in added {
        // Windows' `process.env` has a name in whatever letter case it is asked for.
        if cfg!(windows) && env.keys().any(|given| given.eq_ignore_ascii_case(&key)) {
            continue;
        }
        env.entry(key).or_insert(value);
    }
    Ok(())
}

/// What stops a command before it runs.
#[derive(Debug, thiserror::Error)]
pub enum PrepareError {
    #[error(transparent)]
    Paths(#[from] RuntimePathsError),
    #[error(transparent)]
    EncryptedVault(#[from] EncryptedVault),
}

/// Everything before the command: the launcher's variables, the `.env`, and the move to the
/// configuration root, which is made when it is not a source checkout. The environment it
/// returns is what `process.env` holds in the original from here on: the program hands it to
/// [`environment::adopt`] and to the composition.
pub fn prepare_environment(
    mut env: Env,
    install_root: &str,
    args: &[String],
) -> Result<(RuntimePaths, Env), PrepareError> {
    let cwd = runtime_paths::safe_current_working_directory(install_root);
    launcher_env(&mut env, install_root, args, &cwd);
    overlay_dotenv(&mut env)?;
    let paths = runtime_paths::initialize_runtime_environment(&options(&env))?;
    Ok((paths, env))
}
