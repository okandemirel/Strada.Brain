//! What these files read of the process and the machine.

thread_local! {
    static VARS: std::cell::RefCell<Option<Vec<(String, String)>>> = const { std::cell::RefCell::new(None) };
}

/// `vars` is this thread's `process.env` from here on; `None` is the process's own again. For
/// a program that writes to `process.env` before it uses the runner, and for tests.
pub fn set_env(vars: Option<Vec<(String, String)>>) {
    VARS.set(vars);
}

/// `process.env`, in its order.
/// Runs `run` with one variable set, then puts back what was there: the boot probe's
/// assignment to `process.env`.
pub fn with_var<T>(name: &str, value: &str, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<Vec<(String, String)>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            VARS.set(self.0.take());
        }
    }
    let mut vars = env();
    vars.retain(|(key, _)| key != name);
    vars.push((name.to_owned(), value.to_owned()));
    let _restore = Restore(VARS.replace(Some(vars)));
    run()
}

pub(crate) fn env() -> Vec<(String, String)> {
    if let Some(vars) = VARS.with_borrow(Clone::clone) {
        return vars;
    }
    sb_log::runtime_paths::env_vars()
        .into_iter()
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect()
}

/// `process.env[name]`.
pub(crate) fn var(name: &str) -> Option<String> {
    env()
        .into_iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

/// `process.platform`.
pub(crate) fn platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

pub(crate) fn cwd() -> String {
    std::env::current_dir().map_or_else(|_| "/".to_owned(), |d| d.to_string_lossy().into_owned())
}

/// `os.tmpdir()`.
pub(crate) fn tmpdir() -> String {
    if cfg!(windows) {
        return sb_log::node_process::windows_tmpdir(var);
    }
    let dir = ["TMPDIR", "TMP", "TEMP"]
        .into_iter()
        .find_map(|name| var(name).filter(|value| !value.is_empty()))
        .unwrap_or_else(|| "/tmp".to_owned());
    match dir.strip_suffix('/') {
        Some(shorter) if !shorter.is_empty() => shorter.to_owned(),
        _ => dir,
    }
}

/// `os.totalmem()`, in bytes.
#[cfg(target_os = "linux")]
pub(crate) fn total_memory() -> f64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| {
            let line = text.lines().find_map(|l| l.strip_prefix("MemTotal:"))?;
            let kib: f64 = line.split_whitespace().next()?.parse().ok()?;
            Some(kib * 1024.0)
        })
        .unwrap_or(0.0)
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code, clippy::cast_precision_loss)]
pub(crate) fn total_memory() -> f64 {
    let mut bytes: u64 = 0;
    let mut size = std::mem::size_of::<u64>();
    // SAFETY: the name is a C string, and `bytes` has the size given.
    let failed = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut bytes).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if failed == 0 { bytes as f64 } else { 0.0 }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn total_memory() -> f64 {
    0.0
}

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static RANDOM: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
}

/// For tests: every `Math.random()` of this thread answers `value`.
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_random(value: Option<f64>) {
    RANDOM.set(value);
}

/// `Math.random()`.
pub(crate) fn math_random() -> f64 {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(value) = RANDOM.get() {
        return value;
    }
    let mut bytes = [0_u8; 8];
    // Without a random source Node does not start.
    #[allow(clippy::expect_used)]
    getrandom::fill(&mut bytes).expect("the system gives no random bytes");
    // 53 random bits.
    (u64::from_le_bytes(bytes) >> 11) as f64 / (1_u64 << 53) as f64
}

/// `os.homedir()`: the environment's `HOME`, else the account's.
pub(crate) fn homedir() -> String {
    var("HOME").unwrap_or_else(sb_log::runtime_paths::home_dir)
}

/// `resolveStradaHomeEntry(name)` in this process's environment.
pub(crate) fn strada_home_entry(name: &str) -> String {
    let env: sb_log::runtime_paths::Env = env().into_iter().collect();
    sb_rt::common::strada_home_entry::resolve_strada_home_entry_in(&env, &homedir(), &[name])
}
