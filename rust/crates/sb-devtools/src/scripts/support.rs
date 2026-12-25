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

/// `symlinkSync(target, link, "dir")`.
pub(crate) fn symlink(target: &str, link: &str) -> Result<(), String> {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    #[cfg(not(unix))]
    let made = std::os::windows::fs::symlink_dir(target, link);
    made.map_err(|e| {
        format!(
            "{}, symlink '{target}' -> '{link}'",
            sb_log::node_fs::reason(&e)
        )
    })
}

/// `cpSync(from, to, { recursive: true, force: true })`.
pub(crate) fn copy_tree(from: &str, to: &str, depth: usize) -> Result<(), String> {
    let kind = fs::symlink_metadata(from).map_err(|e| fs_error(&e, "lstat", from))?;
    if depth > 256 {
        return Err("Maximum call stack size exceeded".to_owned());
    }
    if kind.is_dir() {
        if fs::symlink_metadata(to).is_ok_and(|m| !m.is_dir()) {
            return Err(format!(
                "Cannot overwrite non-directory with directory: {to}"
            ));
        }
        fs::create_dir_all(to).map_err(|e| fs_error(&e, "mkdir", to))?;
        for name in names_in(from)? {
            copy_tree(
                &sb_js::path::join(&[from, &name]),
                &sb_js::path::join(&[to, &name]),
                depth + 1,
            )?;
        }
        return Ok(());
    }
    if fs::symlink_metadata(to).is_ok_and(|m| m.is_dir()) {
        return Err(format!(
            "Cannot overwrite directory with non-directory: {to}"
        ));
    }
    let _ = fs::remove_file(to);
    if kind.file_type().is_symlink() {
        let target = fs::read_link(from).map_err(|e| fs_error(&e, "readlink", from))?;
        let target = target.to_string_lossy();
        let target = sb_js::path::resolve(&[&sb_js::path::dirname(from), &target], || {
            sb_js::path::dirname(from)
        });
        return symlink(&target, to);
    }
    fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| fs_error(&e, "copyfile", from))
}

/// `readdirSync(dir)`.
pub(crate) fn names_in(dir: &str) -> Result<Vec<String>, String> {
    let failed = |e: io::Error| fs_error(&e, "scandir", dir);
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}

/// An install of the checkout at `repo_root` in `into`, with a copy of the binary in it, which
/// is the path answered.
///
/// The launcher the binary starts names the folder its program belongs to as the install root,
/// over whatever `STRADA_INSTALL_ROOT` said: run from the checkout, a child under test would
/// take the checkout's `.env` and index its sources. The sources, the build and the
/// dependencies are linked, so the program that runs is the checkout's.
pub(crate) fn stage_install(repo_root: &str, binary: &str, into: &str) -> Result<String, String> {
    let program = sb_js::path::join(&[into, "rust-bin", "strada"]);
    for dir in [
        sb_js::path::dirname(&program),
        sb_js::path::join(&[into, "scripts"]),
    ] {
        fs::create_dir_all(&dir).map_err(|e| fs_error(&e, "mkdir", &dir))?;
    }
    for file in [
        "package.json",
        "strada",
        "strada.js",
        "scripts/source-launcher.mjs",
    ] {
        let from = sb_js::path::join(&[repo_root, file]);
        if exists(&from) {
            copy_tree(&from, &sb_js::path::join(&[into, file]), 0)?;
        }
    }
    for linked in ["src", "dist", "node_modules", "tsconfig.json"] {
        let target = sb_js::path::join(&[repo_root, linked]);
        if exists(&target) {
            symlink(&target, &sb_js::path::join(&[into, linked]))?;
        }
    }
    fs::copy(binary, &program).map_err(|e| fs_error(&e, "copyfile", binary))?;
    Ok(program)
}
