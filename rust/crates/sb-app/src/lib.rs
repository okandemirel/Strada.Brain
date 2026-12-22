//! The part of `src/index.ts`, and of the launcher that starts it, that every command goes
//! through before it runs.

use std::collections::HashMap;

use sb_js::trim;
use sb_log::runtime_paths::{self, Env, RuntimePathOptions, RuntimePaths, RuntimePathsError};

#[cfg(unix)]
pub mod node_stdio;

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
        ..RuntimePathOptions::default()
    }
}

/// `dotenv.config({ path })` of `config.ts`: the `.env` fills in what the environment does not
/// define. A file that cannot be read says nothing.
fn overlay_dotenv(env: &mut Env) {
    let Ok(bytes) = std::fs::read(runtime_paths::resolve_dotenv_path(&options(env))) else {
        return;
    };
    let Ok(parsed) = sb_config::dotenv::parse(&String::from_utf8_lossy(&bytes)) else {
        return;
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
        env.entry(key).or_insert(value);
    }
}

/// Everything before the command: the launcher's variables, the `.env`, and the move to the
/// configuration root, which is made when it is not a source checkout.
pub fn prepare(
    mut env: Env,
    install_root: &str,
    args: &[String],
) -> Result<RuntimePaths, RuntimePathsError> {
    let cwd = runtime_paths::safe_current_working_directory(install_root);
    launcher_env(&mut env, install_root, args, &cwd);
    overlay_dotenv(&mut env);
    runtime_paths::initialize_runtime_environment(&options(&env))
}
