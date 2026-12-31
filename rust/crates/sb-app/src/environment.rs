//! `dotenv.config` writes `process.env`, which is the process's own environment: every reader
//! and every child process sees the values from then on. Here the program does the same with
//! the map [`crate::prepare_environment`] built.

use sb_log::runtime_paths::{self, Env};

/// Makes `env` the environment of this process and of the children it starts. What the program
/// was started with stays readable through [`runtime_paths::startup_env_var_os`].
///
/// # Safety
/// No other thread may be running: the C library reads the environment without a lock.
#[allow(unsafe_code)]
pub unsafe fn adopt(env: &Env) {
    runtime_paths::lay_env(env);
    for (key, value) in env {
        // What `setenv` does not take is left out.
        if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') {
            continue;
        }
        let held = std::env::var_os(key).map(|v| v.to_string_lossy().into_owned());
        if held.as_deref() != Some(value) {
            // SAFETY: the caller runs alone.
            unsafe { std::env::set_var(key, value) };
        }
    }
}
