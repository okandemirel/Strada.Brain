//! The `node:fs` calls of the tools, with Node's words for what fails. Each is made at once, and
//! the caller's `await` is of a ready value until `sb_rt` runs file calls off the spine.

use std::fs;
use std::io::{self, Read};
use std::path::Path;

use sb_log::node_fs;
use sb_rt::common::rename::FsError;

/// The longest string V8 makes.
const MAX_STRING_LENGTH: usize = (1 << 29) - 24;
/// The largest file `readFile` takes.
const MAX_FILE_LENGTH: u64 = i32::MAX as u64;

fn failed(call: &str, path: &str) -> impl Fn(io::Error) -> FsError {
    move |e| FsError::new(&e, &format!("{call} '{path}'"))
}

/// What Node says of a path with a NUL in it.
fn checked(path: &str) -> Result<&str, FsError> {
    if path.contains('\0') {
        return Err(FsError {
            code: "ERR_INVALID_ARG_VALUE".to_owned(),
            message: node_fs::null_byte_path("path", path),
        });
    }
    Ok(path)
}

#[derive(Clone, Copy, Debug)]
pub struct Stats {
    pub is_file: bool,
    pub is_dir: bool,
    pub size: u64,
    pub mtime_ms: f64,
    pub dev: u64,
    pub ino: u64,
}

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static FILE_IDS: std::cell::RefCell<std::collections::HashMap<String, (u64, u64)>> = std::cell::RefCell::default();
}

/// Makes `stat` of this thread answer `(dev, ino)` for `path`, for tests: no disk gives two
/// files whose ids differ beyond what a double holds on demand.
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_file_id(path: &str, id: (u64, u64)) {
    FILE_IDS.with_borrow_mut(|ids| ids.insert(path.to_owned(), id));
}

pub fn stat(path: &str) -> Result<Stats, FsError> {
    let found = fs::metadata(node_fs::named(checked(path)?)).map_err(failed("stat", path))?;
    #[cfg(unix)]
    let (mtime_ms, dev, ino) = {
        use std::os::unix::fs::MetadataExt;
        (
            found.mtime() as f64 * 1e3 + found.mtime_nsec() as f64 / 1e6,
            found.dev(),
            found.ino(),
        )
    };
    #[cfg(not(unix))]
    let (dev, ino) = node_fs::identity(&found, path).map_err(failed("stat", path))?;
    #[cfg(not(unix))]
    let mtime_ms = found
        .modified()
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |since| {
            since.as_secs() as f64 * 1e3 + f64::from(since.subsec_nanos()) / 1e6
        });
    #[cfg(any(test, feature = "test-hooks"))]
    let (dev, ino) = FILE_IDS
        .with_borrow(|ids| ids.get(path).copied())
        .unwrap_or((dev, ino));
    Ok(Stats {
        is_file: found.is_file(),
        is_dir: found.is_dir(),
        size: found.len(),
        mtime_ms,
        dev,
        ino,
    })
}

/// `readFile(path)`.
pub fn read(path: &str) -> Result<Vec<u8>, FsError> {
    let mut opened = fs::File::open(node_fs::named(checked(path)?)).map_err(|e| {
        // Windows refuses to open a directory; Node opens it and its read fails with `EISDIR`.
        if cfg!(windows) && fs::metadata(node_fs::named(path)).is_ok_and(|m| m.is_dir()) {
            FsError::new(&node_fs::node_error("EISDIR"), "read")
        } else {
            failed("open", path)(e)
        }
    })?;
    let size = opened
        .metadata()
        .map_or(0, |m| if m.is_file() { m.len() } else { 0 });
    if size > MAX_FILE_LENGTH {
        return Err(FsError {
            code: "ERR_FS_FILE_TOO_LARGE".to_owned(),
            message: format!("File size ({size}) is greater than 2 GiB"),
        });
    }
    let mut bytes = Vec::new();
    opened
        .read_to_end(&mut bytes)
        .map_err(|e| FsError::new(&e, "read"))?;
    Ok(bytes)
}

/// `readFile(path, "utf-8")`.
#[allow(clippy::disallowed_methods)] // The first limit is in bytes.
pub fn read_utf8(path: &str) -> Result<String, FsError> {
    let text = String::from_utf8_lossy(&read(path)?).into_owned();
    if text.len() > MAX_STRING_LENGTH && sb_js::len16(&text) > MAX_STRING_LENGTH {
        return Err(FsError {
            code: "ERR_STRING_TOO_LONG".to_owned(),
            message: "Cannot create a string longer than 0x1fffffe8 characters".to_owned(),
        });
    }
    Ok(text)
}

pub fn real_path(path: &str) -> Result<String, FsError> {
    node_fs::canonicalize(checked(path)?)
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(failed("realpath", path))
}

/// `mkdir(path, { recursive: true })`.
pub fn make_dirs(path: &str) -> Result<(), FsError> {
    node_fs::make_dirs(Path::new(checked(path)?)).map_err(failed("mkdir", path))
}

pub fn unlink(path: &str) -> Result<(), FsError> {
    node_fs::remove_file(checked(path)?).map_err(failed("unlink", path))
}

/// `readdir(path, { withFileTypes: true })`, and without the types: the names are sorted.
pub fn read_dir(path: &str) -> Result<Vec<sb_js::dir::DirEntry>, FsError> {
    let listed = sb_js::dir::read_dir_sorted(checked(path)?);
    // libuv opens the name first: what cannot be opened fails as that does, and a file is
    // `ENOTDIR`. The standard library lists `name\*`, whose errors say neither.
    #[cfg(windows)]
    let listed = listed.map_err(|error| match std::fs::metadata(sb_js::path::named(path)) {
        Err(opening) => opening,
        Ok(found) if !found.is_dir() => sb_log::node_fs::node_error("ENOTDIR"),
        Ok(_) => error,
    });
    listed.map_err(failed("scandir", path))
}
