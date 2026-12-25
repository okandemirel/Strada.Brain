//! The `node:fs` calls several modules make, with what Node says when they fail, and the path
//! operations of `node:path` with the process's working directory.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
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

/// The error of the call Node names `call` on `file`.
pub(crate) fn error(e: &io::Error, call: &str, file: &str) -> FsError {
    FsError::new(e, &format!("{call} '{file}'"))
}

/// The error of the call Node names `call` from one file to another.
pub(crate) fn error2(e: &io::Error, call: &str, from: &str, to: &str) -> FsError {
    FsError::new(e, &format!("{call} '{from}' -> '{to}'"))
}

/// `mtimeMs` of a stat.
pub(crate) fn mtime_ms(stat: &fs::Metadata) -> f64 {
    stat.mtime() as f64 * 1e3 + stat.mtime_nsec() as f64 / 1e6
}

/// `rmSync(target, { recursive: true, force: true })`, which words its failures its own way.
pub(crate) fn remove_tree(target: &str) -> Result<(), FsError> {
    let found = match fs::symlink_metadata(target) {
        Ok(found) => found,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(rm_error(&e, target)),
    };
    let removed = if found.is_dir() {
        fs::remove_dir_all(target)
    } else {
        fs::remove_file(target)
    };
    match removed {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(rm_error(&e, target)),
        _ => Ok(()),
    }
}

fn rm_error(e: &io::Error, target: &str) -> FsError {
    let reason = node_fs::reason(e);
    let code = reason.split(':').next().unwrap_or_default().to_owned();
    let system = e.to_string();
    let words = system.split(" (os error").next().unwrap_or_default();
    FsError {
        message: format!("{code}, {words}: '{target}'"),
        code,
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
