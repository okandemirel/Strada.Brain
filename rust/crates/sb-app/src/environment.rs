//! `dotenv.config` writes `process.env`, so every reader and every child process of the original
//! sees the values from then on. The process's own environment is never changed here: the map
//! [`crate::prepare_environment`] built is laid over it in `sb_log::runtime_paths`, where the
//! readers ask and from where each child is given it.

use sb_config::core::setup_env_reload::{
    ReloadEnvOptions, SETUP_OWNED_ENV_KEYS, reload_env_after_setup,
};
use sb_config::dotenv::EncryptedVault;
use sb_log::runtime_paths::{self, Env};

fn lay(env: &Env, removed: &[String]) {
    runtime_paths::lay_env(env, removed);
    // The zone is kept below `sb-log`, so it is told.
    if let Some(tz) = env.get("TZ") {
        sb_js::date::set_process_tz(Some(tz));
    }
}

/// Makes `env` the environment the product reads and hands to its children. What the program was
/// started with stays readable through [`runtime_paths::startup_env_var_os`].
pub fn adopt(env: &Env) {
    lay(env, &[]);
}

/// `reloadEnvAfterSetup` on the environment of this process, `env` being the map it was built
/// from: the names the setup owns and the ones the save removed are dropped, and the `.env` at
/// `path` overrides the rest.
pub fn reload(env: &mut Env, path: &str, removed_keys: &[String]) -> Result<(), EncryptedVault> {
    // The variables the skills set are in `process.env`, which the reload writes into.
    runtime_paths::replay_env_changes(env);
    let done = reload_env_after_setup(ReloadEnvOptions {
        path,
        env,
        process_env: None,
        removed_keys,
        home_dir: &runtime_paths::home_dir(),
    });
    // What was dropped stays dropped when the file is then refused.
    let gone: Vec<String> = SETUP_OWNED_ENV_KEYS
        .iter()
        .map(|k| (*k).to_owned())
        .chain(removed_keys.iter().cloned())
        .collect();
    lay(env, &gone);
    done
}

/// What Node does to itself while it starts, which its children inherit: every descriptor above 2
/// is closed to them, and the limit of open files is raised to the highest the system allows.
///
/// For a command that runs in this program. One that is handed to Node with `exec` must not call
/// it: Node has to receive the descriptors.
#[cfg(unix)]
#[allow(unsafe_code)]
pub fn start_as_node() {
    // libuv's `uv_disable_stdio_inheritance`: the first sixteen whether open or not, then up to
    // the first that is not.
    for fd in 3.. {
        // SAFETY: sets one flag of a descriptor, and fails on a number that names none.
        let failed = unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0;
        if failed && fd > 15 {
            break;
        }
    }
    // SAFETY: `getrlimit` and `setrlimit` read and write the one struct given to them.
    unsafe {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        if libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) != 0
            || limit.rlim_cur == limit.rlim_max
        {
            return;
        }
        // Node searches for the highest value the system takes, up to the hard limit where
        // there is one.
        let (mut low, mut high) = if limit.rlim_max == libc::RLIM_INFINITY {
            (limit.rlim_cur, 1 << 20)
        } else {
            (limit.rlim_max, limit.rlim_max)
        };
        loop {
            limit.rlim_cur = low + (high - low) / 2;
            if libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit) != 0 {
                high = limit.rlim_cur;
            } else {
                low = limit.rlim_cur;
            }
            if low + 1 >= high {
                break;
            }
        }
    }
}

/// Node does neither on Windows.
#[cfg(not(unix))]
pub fn start_as_node() {}
