//! `core/setup-env-reload.ts`: the `.env` the wizard just wrote, laid over an environment.

use sb_js::path;
use sb_log::runtime_paths::Env;

use crate::dotenv::{EncryptedVault, check_vault, parse};

/// Keys the setup wizard owns whose absence from the new `.env` means "back to the default".
pub const SETUP_OWNED_ENV_KEYS: [&str; 1] = ["STRADA_DAEMON_ENABLED"];

/// The options of [`reload_env_after_setup`].
pub struct ReloadEnvOptions<'a> {
    pub path: &'a str,
    /// The environment that is changed.
    pub env: &'a mut Env,
    /// `process.env`, where dotenv looks for `DOTENV_KEY`. `None` when `env` is the process' own.
    pub process_env: Option<&'a Env>,
    /// Keys the save deleted from the file.
    pub removed_keys: &'a [String],
    /// `os.homedir()`, for a path that begins with `~`.
    pub home_dir: &'a str,
}

/// Drops the setup-owned and the removed keys, then lets the file override the rest.
pub fn reload_env_after_setup(options: ReloadEnvOptions<'_>) -> Result<(), EncryptedVault> {
    let ReloadEnvOptions {
        path: file,
        env,
        process_env,
        removed_keys,
        home_dir,
    } = options;
    for key in SETUP_OWNED_ENV_KEYS {
        env.remove(key);
    }
    for key in removed_keys {
        env.remove(key);
    }
    let key = process_env.unwrap_or(env).get("DOTENV_KEY").cloned();
    check_vault(file, key.as_deref())?;

    let file = match file.strip_prefix('~') {
        Some(rest) => path::join(&[home_dir, rest]),
        None if file.is_empty() => ".env".to_owned(),
        None => file.to_owned(),
    };
    // What cannot be read or parsed changes nothing: dotenv returns the error, nobody reads it.
    let Ok(bytes) = std::fs::read(sb_log::node_fs::named(&file)) else {
        return Ok(());
    };
    let Ok(parsed) = parse(&String::from_utf8_lossy(&bytes)) else {
        return Ok(());
    };
    for (key, value) in parsed.iter() {
        let Some(value) = value.as_str() else {
            continue;
        };
        let mut value = value.to_string_lossy();
        // `process.env` holds a value up to its first NUL; another object holds all of it.
        if process_env.is_none()
            && let Some(at) = value.find('\0')
        {
            value.truncate(at);
        }
        env.insert(key.to_string_lossy(), value);
    }
    Ok(())
}
