//! What more than one of the scripts takes from Node: temporary directories, the program a
//! `.js` entry runs on, how an exit prints, and errors of the file system.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::atomic::{AtomicU32, Ordering};

use sb_js::JsString;
use sb_js::json::Value;
use sb_log::runtime_paths::Env;

/// `os.tmpdir()`.
pub(crate) fn tmp_dir(env: &Env) -> String {
    // Node's `os.tmpdir()` on Windows: `TEMP`, `TMP`, else the system folder's, and never
    // `TMPDIR`. An environment that names none leaves it to this process's.
    if cfg!(windows) {
        return sb_log::node_process::windows_tmpdir(|name| {
            env.get(name)
                .filter(|value| !value.is_empty())
                .cloned()
                .or_else(|| {
                    // The scripts load no `.env`.
                    sb_log::runtime_paths::startup_env_var_os(name)?
                        .into_string()
                        .ok()
                })
        });
    }
    let given = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(|name| env.get(*name).filter(|d| !d.is_empty()));
    let dir = given.map_or("/tmp", String::as_str);
    match dir.strip_suffix('/') {
        Some(rest) if !rest.is_empty() => rest.to_owned(),
        _ => dir.to_owned(),
    }
}

/// `Date.now()`.
pub(crate) fn date_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64)
}

/// The environment of a child as Node's `spawn` hands it over: on Windows libuv adds what a
/// program cannot run without (`SystemRoot`, `TEMP`, ...) from this process's own.
pub(crate) fn node_child_env(
    env: impl IntoIterator<Item = (String, String)>,
) -> Vec<(String, String)> {
    let env: Vec<_> = env.into_iter().collect();
    #[cfg(windows)]
    let env = sb_proc::host::program_env(&env, |name| {
        sb_log::runtime_paths::startup_env_var_os(name)?
            .into_string()
            .ok()
    });
    env
}

/// `mkdtempSync(path.join(tmpdir(), prefix))`: a folder only its owner enters.
pub(crate) fn make_temp(env: &Env, prefix: &str) -> Result<String, String> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let base = sb_js::path::join(&[&tmp_dir(env), prefix]);
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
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
        match builder.create(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(fs_error(&e, "mkdtemp", &format!("{base}XXXXXX"))),
        }
    }
}

/// [`remove`] for a script that leaves what it cannot clean up.
pub(crate) fn remove_all(path: &str) {
    let _ = remove(path);
}

/// `rmSync(path, { recursive: true, force: true })`: `force` hides only what is already gone.
/// Node words the refusals itself and names only the path it was given.
pub(crate) fn remove(path: &str) -> Result<(), String> {
    let removed = match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(_) => return Ok(()),
    };
    let Err(error) = removed else {
        return Ok(());
    };
    let reason = sb_log::node_fs::reason(&error);
    let (code, words) = match reason.split(':').next().unwrap_or_default() {
        "ENOENT" => return Ok(()),
        "EACCES" => ("EACCES", "Permission denied".to_owned()),
        "EPERM" => ("EPERM", "Operation not permitted".to_owned()),
        "ENOTEMPTY" => ("ENOTEMPTY", "Directory not empty".to_owned()),
        "ENOTDIR" => ("ENOTDIR", "Not a directory".to_owned()),
        _ => {
            let text = error.to_string();
            let text = text.split(" (os error").next().unwrap_or_default();
            ("UNKNOWN", format!("Unknown error: {text}"))
        }
    };
    Err(format!("{code}, {words}: '{path}'"))
}

/// The message of a failed call of `node:fs`.
pub(crate) fn fs_error(error: &io::Error, call: &str, path: &str) -> String {
    format!("{}, {call} '{path}'", sb_log::node_fs::reason(error))
}

/// `mkdirSync(dir, { recursive: true })`.
pub(crate) fn make_dirs(dir: &str) -> Result<(), String> {
    sb_log::node_fs::make_dirs(Path::new(dir)).map_err(|e| fs_error(&e, "mkdir", dir))
}

/// `readFileSync(path, "utf8")`. A directory opens, and refuses only the read, which names no
/// path.
pub(crate) fn read_text(path: &str) -> Result<String, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) if e.kind() == io::ErrorKind::IsADirectory => {
            Err(format!("{}, read", sb_log::node_fs::reason(&e)))
        }
        // Windows refuses the open itself, where libuv opens a directory and the read refuses.
        Err(_) if cfg!(windows) && Path::new(path).is_dir() => {
            let refused = sb_log::node_fs::node_error("EISDIR");
            Err(format!("{}, read", sb_log::node_fs::reason(&refused)))
        }
        Err(e) => Err(fs_error(&e, "open", path)),
    }
}

/// What `path.join` says of a part that is no text.
pub(crate) fn not_a_path(value: &Value) -> String {
    let received = match value {
        Value::Undefined => "undefined".to_owned(),
        Value::Null => "null".to_owned(),
        Value::Bool(b) => format!("type boolean ({b})"),
        Value::Number(n) => format!("type number ({})", sb_js::number::number_to_string(*n)),
        Value::String(_) => "type string".to_owned(),
        Value::Array(_) => "an instance of Array".to_owned(),
        Value::Object(_) => "an instance of Object".to_owned(),
    };
    format!("The \"path\" argument must be of type string. Received {received}")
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

/// Whether an entry is a program of its own, as the `strada` binary is; Node runs all others.
pub(crate) fn is_program(entry: &str) -> bool {
    #[cfg(unix)]
    let runs = |m: &fs::Metadata| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111;
    #[cfg(not(unix))]
    let runs = |_: &fs::Metadata| 1;
    let script = [".js", ".mjs", ".cjs"].iter().any(|e| entry.ends_with(e));
    !script && fs::metadata(entry).is_ok_and(|m| m.is_file() && runs(&m) != 0)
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
        (libc::SIGXCPU, "SIGXCPU"),
        (libc::SIGXFSZ, "SIGXFSZ"),
        (libc::SIGVTALRM, "SIGVTALRM"),
        (libc::SIGPROF, "SIGPROF"),
        (libc::SIGIO, "SIGIO"),
        (libc::SIGSYS, "SIGSYS"),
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
pub(crate) fn last_units(text: &str, n: usize) -> JsString {
    let text = JsString::from(text);
    text.slice(text.units().len().saturating_sub(n) as i64, None)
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

/// The message of a copy Node hands to the C++ library: the system's own words.
fn copy_error(error: &io::Error, path: &str) -> String {
    let code = sb_log::node_fs::reason(error);
    let code = code.split(':').next().unwrap_or_default();
    let text = error.to_string();
    let text = text.split(" (os error").next().unwrap_or_default();
    format!("{code}, {text} '{path}'")
}

#[cfg(unix)]
fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file(_: &fs::Metadata, _: &fs::Metadata) -> bool {
    false
}

/// `cpSync(from, to, { recursive: true, force: true })`.
pub(crate) fn copy_tree(from: &str, to: &str) -> Result<(), String> {
    // A link that leads nowhere is refused as if it were not there.
    let kind = fs::metadata(from)
        .and_then(|_| fs::symlink_metadata(from))
        .map_err(|e| fs_error(&e, "lstat", from))?;
    let there = fs::symlink_metadata(to).ok();
    if let Some(there) = &there {
        if kind.is_dir() && !there.is_dir() {
            return Err(format!(
                "Cannot overwrite non-directory {to} with directory {from}"
            ));
        }
        if !kind.is_dir() && there.is_dir() {
            return Err(format!(
                "Cannot overwrite directory {to} with non-directory {from}"
            ));
        }
    }
    if kind.is_dir() {
        let above = Path::new(to).ancestors().skip(1);
        if above
            .filter_map(|dir| fs::metadata(dir).ok())
            .any(|dir| same_file(&dir, &kind))
        {
            return Err(format!(
                "Cannot copy {from}/ to a subdirectory of self {to}"
            ));
        }
        return copy_dir(from, to, &kind);
    }
    if kind.is_symlink() {
        let target = fs::read_link(from).map_err(|e| fs_error(&e, "readlink", from))?;
        let base = sb_js::path::dirname(from);
        let target = sb_js::path::resolve(&[&base, &target.to_string_lossy()], || base.clone());
        if there.is_some_and(|m| m.is_symlink()) {
            fs::metadata(to).map_err(|e| fs_error(&e, "stat", to))?;
            fs::remove_file(to).map_err(|e| fs_error(&e, "unlink", to))?;
        }
        return symlink(&target, to);
    }
    if !kind.is_file() {
        #[cfg(unix)]
        let pipe = std::os::unix::fs::FileTypeExt::is_fifo(&kind.file_type());
        #[cfg(not(unix))]
        let pipe = false;
        let what = if pipe { "FIFO pipe" } else { "socket file" };
        return Err(format!("Cannot copy a {what}: {to}"));
    }
    if there.is_some() {
        fs::remove_file(to).map_err(|e| fs_error(&e, "unlink", to))?;
    }
    fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| fs_error(&e, "copyfile", from))
}

/// What is in one directory into another. Unlike the top of the copy, a link in the way is
/// written through, and a link that is copied names the end of its chain.
fn copy_dir(from: &str, to: &str, kind: &fs::Metadata) -> Result<(), String> {
    let made = match fs::create_dir(to) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && Path::new(to).is_dir() => false,
        Err(e) => return Err(copy_error(&e, to)),
    };
    for name in names_in(from)? {
        let source = sb_js::path::join(&[from, &name]);
        let target = sb_js::path::join(&[to, &name]);
        let kind = fs::symlink_metadata(&source).map_err(|e| copy_error(&e, &source))?;
        let there = fs::metadata(&target).ok();
        if kind.is_symlink() {
            let end = link_end(&source).map_err(|e| copy_error(&e, to))?;
            if let Some(there) = there {
                if fs::symlink_metadata(&target).is_ok_and(|m| m.is_symlink()) {
                    fs::remove_file(&target).map_err(|e| copy_error(&e, to))?;
                } else if there.is_file() {
                    let taken = io::Error::from_raw_os_error(EXISTS);
                    return Err(copy_error(&taken, &target));
                }
            }
            #[cfg(unix)]
            let made = std::os::unix::fs::symlink(&end, &target);
            #[cfg(not(unix))]
            let made = std::os::windows::fs::symlink_dir(&end, &target);
            made.map_err(|e| copy_error(&e, to))?;
        } else if kind.is_dir() {
            copy_dir(&source, &target, &kind)?;
        } else if kind.is_file() {
            if there.is_some_and(|m| !m.is_file()) {
                let refused = io::Error::from_raw_os_error(INVALID);
                return Err(copy_error(&refused, to));
            }
            fs::copy(&source, &target).map_err(|e| copy_error(&e, to))?;
        }
    }
    // Last: a folder that may not be written has to be filled first.
    if made {
        fs::set_permissions(to, kind.permissions()).map_err(|e| copy_error(&e, to))?;
    }
    Ok(())
}

#[cfg(unix)]
const EXISTS: i32 = libc::EEXIST;
#[cfg(unix)]
const INVALID: i32 = libc::EINVAL;
// ERROR_ALREADY_EXISTS and ERROR_INVALID_PARAMETER.
#[cfg(not(unix))]
const EXISTS: i32 = 183;
#[cfg(not(unix))]
const INVALID: i32 = 87;

/// `weakly_canonical` of where a link points: the part of it that exists without its links,
/// and the rest as it is written.
fn link_end(link: &str) -> io::Result<PathBuf> {
    let mut there = PathBuf::from(sb_js::path::dirname(link));
    let mut rest = PathBuf::new();
    for part in fs::read_link(link)?.components() {
        if rest.as_os_str().is_empty() {
            let next = there.join(part);
            match fs::metadata(&next) {
                Ok(_) => {
                    there = next;
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) if e.kind() == io::ErrorKind::NotADirectory => {}
                Err(e) => return Err(e),
            }
        }
        rest.push(part);
    }
    let there = sb_log::node_fs::canonicalize(there)?;
    if rest.as_os_str().is_empty() {
        return Ok(there);
    }
    let whole = there.join(rest).to_string_lossy().into_owned();
    Ok(PathBuf::from(sb_js::path::normalize(&whole)))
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
        make_dirs(&dir)?;
    }
    for file in [
        "package.json",
        "strada",
        "strada.js",
        "scripts/source-launcher.mjs",
    ] {
        let from = sb_js::path::join(&[repo_root, file]);
        if exists(&from) {
            copy_tree(&from, &sb_js::path::join(&[into, file]))?;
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

/// Takes the Node product out of a staged install: `src` goes, and `dist/index.js` fails, so
/// a program that hands a command to Node instead of running it cannot pass a smoke of the
/// native program.
pub(crate) fn bar_node_product(repo_root: &str, into: &str) -> Result<(), String> {
    let src = sb_js::path::join(&[into, "src"]);
    let _ = fs::remove_file(&src);
    let dist = sb_js::path::join(&[into, "dist"]);
    let _ = fs::remove_file(&dist);
    make_dirs(&dist)?;
    let built = sb_js::path::join(&[repo_root, "dist"]);
    if let Ok(entries) = fs::read_dir(&built) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name != "index.js" {
                symlink(
                    &sb_js::path::join(&[&built, &name]),
                    &sb_js::path::join(&[&dist, &name]),
                )?;
            }
        }
    }
    let index = sb_js::path::join(&[&dist, "index.js"]);
    fs::write(&index, NODE_BARRED).map_err(|e| fs_error(&e, "open", &index))
}

const NODE_BARRED: &str = "console.error(\"smoke: the native program handed this command to Node\");\nprocess.exit(97);\n";

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_barred_install_keeps_the_built_files_and_not_the_node_product() {
        let root = super::make_temp(&super::Env::default(), "strada-bar-").unwrap();
        let (repo, app) = (format!("{root}/repo"), format!("{root}/app"));
        fs::create_dir_all(format!("{repo}/src")).unwrap();
        fs::create_dir_all(format!("{repo}/dist/common")).unwrap();
        fs::write(format!("{repo}/dist/index.js"), "product").unwrap();
        fs::write(format!("{repo}/strada"), "program").unwrap();
        let program = super::stage_install(&repo, &format!("{repo}/strada"), &app).unwrap();
        super::bar_node_product(&repo, &app).unwrap();
        let index = fs::read_to_string(format!("{app}/dist/index.js")).unwrap();
        let built = fs::metadata(format!("{app}/dist/common")).is_ok();
        let source = fs::metadata(format!("{app}/src")).is_ok();
        let original = fs::read_to_string(format!("{repo}/dist/index.js")).unwrap();
        let staged = fs::read_to_string(program).unwrap();
        fs::remove_dir_all(&root).unwrap();
        assert!(index.contains("process.exit(97)"), "{index}");
        assert_eq!(
            (built, source, original.as_str(), staged.as_str()),
            (true, false, "product", "program")
        );
    }

    /// Tells the order only to a user the modes hold for, which root is not.
    #[test]
    fn a_folder_that_may_not_be_written_is_copied_with_what_it_holds() {
        let root = super::make_temp(&super::Env::default(), "strada-copy-").unwrap();
        let (from, to) = (format!("{root}/from"), format!("{root}/to"));
        fs::create_dir_all(format!("{from}/shut")).unwrap();
        fs::write(format!("{from}/shut/f"), "text").unwrap();
        fs::set_permissions(format!("{from}/shut"), Permissions::from_mode(0o555)).unwrap();
        let copied = super::copy_tree(&from, &to);
        let mode = fs::metadata(format!("{to}/shut")).map(|m| m.permissions().mode() & 0o777);
        let text = fs::read_to_string(format!("{to}/shut/f"));
        for dir in [&from, &to] {
            let _ = fs::set_permissions(format!("{dir}/shut"), Permissions::from_mode(0o755));
        }
        fs::remove_dir_all(&root).unwrap();
        copied.unwrap();
        assert_eq!((mode.unwrap(), text.unwrap().as_str()), (0o555, "text"));
    }
}

/// How a script that did not catch `error` names it.
pub(crate) fn thrown(error: &sb_js::JsError) -> String {
    format!("{:?}: {}", error.kind, error.message)
}

/// The line Node prints for what a script did not catch, without its stack.
pub(crate) fn uncaught(message: &str) -> String {
    let named = message
        .split_once(": ")
        .is_some_and(|(name, _)| name.contains("Error"));
    if named {
        message.to_owned()
    } else {
        format!("Error: {message}")
    }
}
