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
