//! The `node:fs` calls several modules make, with what Node says when they fail, and the path
//! operations of `node:path` with the process's working directory.

use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use sb_js::path;
use sb_log::node_fs;
use sb_log::runtime_paths::safe_current_working_directory;
use sb_rt::common::rename::FsError;

fn cwd() -> String {
    safe_current_working_directory("/")
}

/// `path.resolve(...parts)`.
pub(crate) fn resolve(parts: &[&str]) -> String {
    path::resolve(parts, cwd)
}

/// `path.relative(from, to)`.
pub(crate) fn relative(from: &str, to: &str) -> String {
    path::relative(from, to, cwd)
}

/// An `fs/promises` call: the work happens at the call, and the answer comes a turn later.
pub(crate) async fn io<T>(done: T) -> T {
    sb_rt::set_immediate().await;
    done
}

/// `existsSync`.
pub(crate) fn exists(file: &str) -> bool {
    Path::new(file).exists()
}

/// `readFileSync(file, "utf8")`; `at` in a failure is the call Node names.
pub(crate) fn read_text(file: &str) -> io::Result<String> {
    Ok(String::from_utf8_lossy(&fs::read(file)?).into_owned())
}

/// What Node says of a path with a NUL in it, before it asks the system; `argument` is its
/// name for the parameter.
fn null_byte(argument: &str, file: &str) -> Option<FsError> {
    file.contains('\0').then(|| FsError {
        code: "ERR_INVALID_ARG_VALUE".to_owned(),
        message: node_fs::null_byte_path(argument, file),
    })
}

/// The error of the call Node names `call` on `file`.
pub(crate) fn error(e: &io::Error, call: &str, file: &str) -> FsError {
    null_byte("path", file).unwrap_or_else(|| FsError::new(e, &format!("{call} '{file}'")))
}

/// The error of the call Node names `call` from one file to another.
pub(crate) fn error2(e: &io::Error, call: &str, from: &str, to: &str) -> FsError {
    let (source, target) = match call {
        "rename" => ("oldPath", "newPath"),
        _ => ("src", "dest"),
    };
    null_byte(source, from)
        .or_else(|| null_byte(target, to))
        .unwrap_or_else(|| FsError::new(e, &format!("{call} '{from}' -> '{to}'")))
}

/// `mtimeMs` of a stat.
pub(crate) fn mtime_ms(stat: &fs::Metadata) -> f64 {
    coarse_ms(stat.mtime() as f64 * 1e3 + stat.mtime_nsec() as f64 / 1e6)
}

/// A file time as the file system keeps it; a test may make its clock tick more coarsely.
#[cfg(not(any(test, feature = "test-hooks")))]
pub(crate) fn coarse_ms(ms: f64) -> f64 {
    ms
}

#[cfg(any(test, feature = "test-hooks"))]
pub(crate) use coarse_clock::coarse_ms;

/// The stand-in for a file system whose clock ticks coarsely, and for a slow seed.
#[cfg(any(test, feature = "test-hooks"))]
pub mod coarse_clock {
    use std::cell::{Cell, RefCell};

    type Hook = (String, Box<dyn FnOnce()>);

    thread_local! {
        static TICK_MS: Cell<Option<f64>> = const { Cell::new(None) };
        static AHEAD_MS: Cell<f64> = const { Cell::new(0.0) };
        static BEFORE_STAT: RefCell<Option<Hook>> = RefCell::default();
    }

    /// Every file time is rounded down to a multiple of `ms` from here on.
    pub fn tick_every(ms: f64) {
        TICK_MS.set(Some(ms));
    }

    /// Runs once, right before the seed's first stat of a path under `prefix`.
    pub fn before_stat_under(prefix: &str, run: impl FnOnce() + 'static) {
        BEFORE_STAT.set(Some((prefix.to_owned(), Box::new(run))));
    }

    /// The seed's `Date.now()` is `ms` ahead from here on.
    pub fn run_ahead(ms: f64) {
        AHEAD_MS.set(ms);
    }

    pub(crate) fn coarse_ms(ms: f64) -> f64 {
        TICK_MS.get().map_or(ms, |tick| (ms / tick).floor() * tick)
    }

    pub(crate) fn stat_called(file: &str) {
        let hook = BEFORE_STAT
            .with_borrow_mut(|slot| slot.take_if(|(prefix, _)| file.starts_with(prefix.as_str())));
        if let Some((_, run)) = hook {
            run();
        }
    }

    pub(crate) fn ahead_ms() -> f64 {
        AHEAD_MS.get()
    }
}

/// The tests' stand-in for a file system that refuses a call.
#[cfg(any(test, feature = "test-hooks"))]
pub mod faults {
    use std::cell::RefCell;
    use std::rc::Rc;

    /// The error number for a call named as Node names it, on one file or from one to another.
    type Refusal = Rc<dyn Fn(&str, &str, &str) -> Option<i32>>;

    thread_local! {
        static REFUSAL: RefCell<Option<Refusal>> = const { RefCell::new(None) };
    }

    pub fn refuse(refusal: Option<Refusal>) {
        REFUSAL.set(refusal);
    }

    pub(super) fn of(call: &str, from: &str, to: &str) -> std::io::Result<()> {
        let refusal = REFUSAL.with_borrow(Clone::clone);
        match refusal.and_then(|refusal| refusal(call, from, to)) {
            Some(code) => Err(std::io::Error::from_raw_os_error(code)),
            None => Ok(()),
        }
    }
}

/// Whether the call may go ahead: always, but for a test's fault.
pub(crate) fn allowed(_call: &str, _from: &str, _to: &str) -> io::Result<()> {
    #[cfg(any(test, feature = "test-hooks"))]
    faults::of(_call, _from, _to)?;
    Ok(())
}

/// `readFile` of either interface: a folder opens and fails at the read, which names no file.
pub(crate) fn read(file: &str) -> Result<Vec<u8>, FsError> {
    let opened = allowed("open", file, "").and_then(|()| File::open(file));
    let mut source = opened.map_err(|e| error(&e, "open", file))?;
    let mut bytes = Vec::new();
    match source.read_to_end(&mut bytes) {
        Ok(_) => Ok(bytes),
        Err(e) => Err(FsError::new(&e, "read")),
    }
}

/// `writeFile` of either interface.
pub(crate) fn write(file: &str, bytes: &[u8]) -> Result<(), FsError> {
    let mut target = File::create(file).map_err(|e| error(&e, "open", file))?;
    target
        .write_all(bytes)
        .map_err(|e| FsError::new(&e, "write"))
}

/// `fsp.copyFile(from, to)`: a copy that fails once the target is open takes the target away.
/// The target gets the source's times before its bytes, so an empty copy keeps them, and the
/// source's owner and group where the system allows it.
pub(crate) fn copy_file(from: &str, to: &str) -> Result<(), FsError> {
    let copied = || -> io::Result<()> {
        allowed("copyfile", from, to)?;
        let mut source = File::open(from)?;
        let found = source.metadata()?;
        let mut target = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(found.mode())
            .open(to)?;
        let there = target.metadata()?;
        if (found.dev(), found.ino()) == (there.dev(), there.ino()) {
            return Ok(());
        }
        let filled = target
            .set_len(0)
            .and_then(|()| {
                let _ = found.accessed().and_then(|accessed| {
                    let times = fs::FileTimes::new().set_accessed(accessed);
                    target.set_times(times.set_modified(found.modified()?))
                });
                let _ = std::os::unix::fs::fchown(&target, Some(found.uid()), Some(found.gid()));
                target.set_permissions(found.permissions())
            })
            .and_then(|()| match cfg!(target_os = "macos") && found.is_dir() {
                // The copyfile(3) that libuv calls there says this of a folder.
                true => Err(io::Error::from_raw_os_error(libc::ENOTSUP)),
                false => io::copy(&mut source, &mut target),
            });
        if filled.is_err() {
            let _ = fs::remove_file(to);
        }
        filled.map(drop)
    };
    copied().map_err(|e| error2(&e, "copyfile", from, to))
}

/// `rmSync(target, { recursive: true, force: true })`, which words its failures its own way.
pub(crate) fn remove_tree(target: &str) -> Result<(), FsError> {
    // A folder on the way that is a file leaves nothing there to remove.
    let gone = |e: &io::Error| {
        matches!(
            e.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        )
    };
    let removed = fs::symlink_metadata(target).and_then(|found| {
        if found.is_dir() {
            fs::remove_dir_all(target)
        } else {
            fs::remove_file(target)
        }
    });
    match removed {
        Err(e) if !gone(&e) => Err(rm_error(&e, target)),
        _ => Ok(()),
    }
}

fn rm_error(e: &io::Error, target: &str) -> FsError {
    let system = e.to_string();
    let words = system.split(" (os error").next().unwrap_or_default();
    let named = [libc::EPERM, libc::EACCES, libc::ENOTEMPTY];
    if !e.raw_os_error().is_some_and(|code| named.contains(&code)) {
        return FsError {
            code: String::new(),
            message: format!(", Unknown error: {words} '{target}'"),
        };
    }
    let reason = node_fs::reason(e);
    let code = reason.split(':').next().unwrap_or_default().to_owned();
    FsError {
        message: format!("{code}, {words}: '{target}'"),
        code,
    }
}

/// `fsp.rm(target, { force: true })`.
pub(crate) fn remove_file(target: &str) -> Result<(), FsError> {
    match fs::symlink_metadata(target) {
        Ok(found) if found.is_dir() => {
            return Err(FsError {
                code: "ERR_FS_EISDIR".to_owned(),
                message: format!(
                    "Path is a directory: rm returned EISDIR (is a directory) {target}"
                ),
            });
        }
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(error(&e, "lstat", target)),
    }
    match fs::remove_file(target) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        // It then tries the file as a folder, and that is the failure it tells.
        Err(e) if e.raw_os_error() == Some(libc::EPERM) => {
            let not_a_folder = io::Error::from_raw_os_error(libc::ENOTDIR);
            Err(error(&not_a_folder, "scandir", target))
        }
        removed => removed.map_err(|e| error(&e, "unlink", target)),
    }
}

/// `realpathSync.native` and `fsp.realpath`.
pub(crate) fn real_path(file: &str) -> Option<String> {
    let real = fs::canonicalize(file).ok()?;
    Some(real.to_string_lossy().into_owned())
}

/// `mkdirSync(dir, { recursive: true })`, with Node's words for a failure.
pub(crate) fn make_dirs(dir: &str) -> Result<(), FsError> {
    node_fs::make_dirs(Path::new(dir)).map_err(|e| error(&e, "mkdir", dir))
}

/// `fsp.mkdir(dir, { recursive: true })`. Unlike the synchronous call it names the folder it
/// stopped at, and a link to nothing on the way is not a folder.
pub(crate) fn make_dirs_async(dir: &str) -> Result<(), FsError> {
    if let Some(refused) = null_byte("path", dir) {
        return Err(refused);
    }
    let mut pending = vec![dir];
    while let Some(next) = pending.pop() {
        let Err(e) = fs::create_dir(next) else {
            continue;
        };
        let stopped = |code: i32| Err(error(&io::Error::from_raw_os_error(code), "mkdir", next));
        let code = e.raw_os_error().unwrap_or_default();
        match code {
            libc::EACCES | libc::ENOSPC | libc::ENOTDIR | libc::EPERM => return stopped(code),
            libc::ENOENT => {
                if let Some((up, _)) = next.rsplit_once('/') {
                    pending.extend([next, up]);
                }
                continue;
            }
            _ => {}
        }
        match fs::metadata(next) {
            Ok(found) if found.is_dir() => {}
            _ if code == libc::EEXIST && !pending.is_empty() => return stopped(libc::ENOTDIR),
            Ok(_) => return stopped(libc::EEXIST),
            Err(e) => return stopped(e.raw_os_error().unwrap_or_default()),
        }
    }
    Ok(())
}

/// Failures no recorded world can hold, each with what Node 26 gave.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    // Linux only: it needs a device or a process file.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_write_that_fails_names_no_file() {
        let failed = write("/dev/full", b"x").unwrap_err();
        assert_eq!(failed.message, "ENOSPC: no space left on device, write");
    }

    #[test]
    fn a_copy_that_fails_takes_the_target_away() {
        let dir = sb_replay::TempDir::new().unwrap();
        let (from, to) = (dir.join("d"), dir.join("x"));
        fs::create_dir(&from).unwrap();
        fs::write(&to, "full").unwrap();
        let failed = copy_file(&from, &to).unwrap_err();
        // Both as Node answers on that system.
        let reason = match cfg!(target_os = "macos") {
            true => "ENOTSUP: operation not supported on socket",
            false => "EISDIR: illegal operation on a directory",
        };
        let expected = format!("{reason}, copyfile '{from}' -> '{to}'");
        assert_eq!(failed.message, expected);
        assert!(!exists(&to));
    }

    // Linux only: it needs a device or a process file.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_that_may_not_be_removed() {
        let file = "/proc/self/stat";
        assert_eq!(
            remove_file(file).unwrap_err().message,
            "ENOTDIR: not a directory, scandir '/proc/self/stat'"
        );
        assert_eq!(
            remove_tree(file).unwrap_err().message,
            "EPERM, Operation not permitted: '/proc/self/stat'"
        );
    }
}
