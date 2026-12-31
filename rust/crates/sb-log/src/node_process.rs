//! What Node answers about processes and the machine: `process.kill(pid, 0)` and
//! `os.hostname()`. Lock files shared with the Node original name both.

/// `process.kill(pid, 0)` does not say the process is gone.
#[cfg(unix)]
pub fn process_is_alive(pid: f64) -> bool {
    // Node refuses a pid that is not a 32-bit integer before it asks anybody.
    if pid != f64::from(pid as i32) {
        return false;
    }
    // SAFETY: signal 0 delivers nothing; the call only reports whether it could.
    #[allow(unsafe_code)]
    let sent = unsafe { libc::kill(pid as i32, 0) };
    sent == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// No way to ask without a new dependency: a named holder is taken to be running, so its lock
/// is never broken. To solve before a Windows build.
#[cfg(not(unix))]
pub fn process_is_alive(_pid: f64) -> bool {
    true
}

/// `os.hostname()`.
#[cfg(unix)]
pub fn host_name() -> String {
    let mut buffer = [0_u8; 256];
    // SAFETY: the pointer and the length are those of `buffer`, which outlives the call.
    #[allow(unsafe_code)]
    let failed = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } != 0;
    if failed {
        return String::new();
    }
    let name = buffer.split(|byte| *byte == 0).next().unwrap_or_default();
    String::from_utf8_lossy(name).into_owned()
}

#[cfg(not(unix))]
pub fn host_name() -> String {
    // `os.hostname()`, which `process.env` does not change.
    crate::runtime_paths::startup_env_var_os("COMPUTERNAME")
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}
