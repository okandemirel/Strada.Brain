//! What more than one of the scripts takes from Node: temporary directories, the program a
//! `.js` entry runs on, how an exit prints, and errors of the file system.

use std::fs;
use std::io;
use std::path::Path;
use std::process::ExitStatus;
use std::sync::atomic::{AtomicU32, Ordering};

use sb_log::runtime_paths::Env;

/// `os.tmpdir()`.
pub(crate) fn tmp_dir(env: &Env) -> String {
    let given = env
        .get("TMPDIR")
        .map(String::as_str)
        .filter(|d| !d.is_empty());
    let dir = given.unwrap_or("/tmp");
    match dir.strip_suffix('/') {
        Some(rest) if !rest.is_empty() => rest.to_owned(),
        _ => dir.to_owned(),
    }
}

/// `mkdtempSync(path.join(tmpdir(), prefix))`.
pub(crate) fn make_temp(env: &Env, prefix: &str) -> io::Result<String> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let base = sb_js::path::join(&[&tmp_dir(env), prefix]);
    loop {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let mut value = u64::from(seed) ^ (u64::from(std::process::id()) << 20);
        value = value.wrapping_add(u64::from(NEXT.fetch_add(1, Ordering::SeqCst)) * 7919);
        let mut suffix = String::new();
        for _ in 0..6 {
            const ALPHABET: &[u8] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefghijklmnopqrstuvwxyz";
            let at = (value % ALPHABET.len() as u64) as usize;
            suffix.push(ALPHABET.get(at).map_or('a', |b| char::from(*b)));
            value /= ALPHABET.len() as u64;
        }
        let path = format!("{base}{suffix}");
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
}

/// `rmSync(path, { recursive: true, force: true })`.
pub(crate) fn remove_all(path: &str) {
    let result = match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(_) => return,
    };
    // `force` hides only what is already gone; a script that cannot clean up leaves it.
    let _ = result;
}

/// The message of a failed call of `node:fs`.
pub(crate) fn fs_error(error: &io::Error, call: &str, path: &str) -> String {
    format!("{}, {call} '{path}'", sb_log::node_fs::reason(error))
}

pub(crate) fn exists(path: &str) -> bool {
    Path::new(path).exists()
}

/// `process.execPath`: the Node that runs the JavaScript the tools start.
pub(crate) fn node_program(env: &Env) -> String {
    env.get("STRADA_NODE_PATH")
        .filter(|p| !p.is_empty())
        .cloned()
        .unwrap_or_else(|| "node".to_owned())
}

/// Whether an entry is a script Node runs; anything else is a program of its own.
pub(crate) fn is_script(entry: &str) -> bool {
    [".js", ".mjs", ".cjs"].iter().any(|e| entry.ends_with(e))
}

/// `SIGKILL` and its like, as Node names the signal a child died of.
#[cfg(unix)]
fn signal_name(signal: i32) -> String {
    let names = [
        (libc::SIGHUP, "SIGHUP"),
        (libc::SIGINT, "SIGINT"),
        (libc::SIGQUIT, "SIGQUIT"),
        (libc::SIGILL, "SIGILL"),
        (libc::SIGTRAP, "SIGTRAP"),
        (libc::SIGABRT, "SIGABRT"),
        (libc::SIGBUS, "SIGBUS"),
        (libc::SIGFPE, "SIGFPE"),
        (libc::SIGKILL, "SIGKILL"),
        (libc::SIGUSR1, "SIGUSR1"),
        (libc::SIGSEGV, "SIGSEGV"),
        (libc::SIGUSR2, "SIGUSR2"),
        (libc::SIGPIPE, "SIGPIPE"),
        (libc::SIGALRM, "SIGALRM"),
        (libc::SIGTERM, "SIGTERM"),
    ];
    names
        .iter()
        .find(|(n, _)| *n == signal)
        .map_or_else(|| signal.to_string(), |(_, name)| (*name).to_owned())
}

/// The `code` and `signal` of an `exit` event, as they print.
pub(crate) fn exit_of(status: ExitStatus) -> (Option<i32>, Option<String>) {
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&status).map(signal_name);
    #[cfg(not(unix))]
    let signal = None;
    (status.code(), signal)
}

pub(crate) fn or_null<T: ToString>(value: Option<&T>) -> String {
    value.map_or_else(|| "null".to_owned(), ToString::to_string)
}

/// `child.kill(signal)`.
#[cfg(unix)]
pub(crate) fn send_signal(pid: u32, signal: libc::c_int) {
    if let Ok(pid) = libc::pid_t::try_from(pid) {
        // SAFETY: `kill` takes two numbers; the child is not reaped yet, so the pid is its own.
        #[allow(unsafe_code)]
        unsafe {
            libc::kill(pid, signal);
        }
    }
}

/// `.slice(-n)` of a string, counted in UTF-16 units.
pub(crate) fn last_units(text: &str, n: usize) -> String {
    let start = sb_js::len16(text).saturating_sub(n);
    sb_js::slice16(text, start as i64, None).into_owned()
}

/// The last line with anything in it: `.trim().split("\n").filter(Boolean).pop()`.
pub(crate) fn last_line(text: &str) -> Option<&str> {
    sb_js::trim(text).split('\n').rfind(|l| !l.is_empty())
}

/// `pathToFileURL(path).href` of an absolute path; no space is left in it, which is what
/// `NODE_OPTIONS` splits at.
pub(crate) fn file_url(path: &str) -> String {
    let mut url = String::from("file://");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            url.push(char::from(byte));
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}
