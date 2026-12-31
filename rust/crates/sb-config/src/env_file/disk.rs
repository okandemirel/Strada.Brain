//! The `fs/promises` calls of the original. Each is a future, so the port awaits where the
//! original does. They are ready at once until `sb_rt::blocking` exists, and only the bodies
//! here change then.

use std::fs::{self, File, OpenOptions};
use std::future::{Ready, ready};
use std::io::{self, Read, Write};

use sb_log::node_fs::named;

/// Why `readFile(file, "utf-8")` failed.
pub(super) enum ReadError {
    Open(io::Error),
    Read(io::Error),
}

impl ReadError {
    pub(super) fn not_found(&self) -> bool {
        matches!(self, ReadError::Open(e) if e.kind() == io::ErrorKind::NotFound)
    }
}

/// Why `writeFile(file, content)` failed.
pub(super) enum WriteError {
    Open(io::Error),
    Write(io::Error),
}

/// Whether an open was refused only because it asked for a directory: Windows refuses it here,
/// while Node's open takes a directory and its read fails with `EISDIR`.
pub(crate) fn is_directory_refusal(e: &io::Error, file: &str) -> bool {
    cfg!(windows)
        && e.kind() == io::ErrorKind::PermissionDenied
        && fs::metadata(named(file)).is_ok_and(|m| m.is_dir())
}

/// `readFile(file, "utf-8")`: bytes that are no UTF-8 become U+FFFD, and a BOM stays.
pub(super) fn read_text(file: &str) -> Ready<Result<String, ReadError>> {
    let read = || {
        let mut opened = File::open(named(file)).map_err(|e| {
            if is_directory_refusal(&e, file) {
                ReadError::Read(sb_log::node_fs::node_error("EISDIR"))
            } else {
                ReadError::Open(e)
            }
        })?;
        let mut bytes = Vec::new();
        opened.read_to_end(&mut bytes).map_err(ReadError::Read)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    ready(read())
}

/// The file's modification time as `stats.mtimeMs` gives it.
#[cfg(unix)]
pub(super) fn mtime_ms(file: &str) -> Ready<io::Result<f64>> {
    use std::os::unix::fs::MetadataExt;
    ready(fs::metadata(named(file)).map(|m| m.mtime() as f64 * 1e3 + m.mtime_nsec() as f64 / 1e6))
}

#[cfg(not(unix))]
pub(super) fn mtime_ms(file: &str) -> Ready<io::Result<f64>> {
    let since = |m: fs::Metadata| {
        m.modified()
            .map(|at| at.duration_since(std::time::UNIX_EPOCH))
    };
    ready(
        fs::metadata(named(file))
            .and_then(since)
            .map(|at| at.map_or(0.0, |d| d.as_secs_f64() * 1e3)),
    )
}

/// Only its owner may read what is opened here, as `open(file, flags, 0o600)` has it.
fn private(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

/// `open(file, "wx", 0o600)`.
pub(super) fn open_exclusive(file: &str) -> Ready<io::Result<File>> {
    let mut options = OpenOptions::new();
    let opened = private(options.write(true).create_new(true)).open(named(file));
    // Windows refuses a folder here with `EPERM`; libuv, which may open one, says it exists.
    #[cfg(windows)]
    let opened = opened.map_err(|error| {
        if error.kind() == io::ErrorKind::PermissionDenied && named(file).is_dir() {
            io::Error::from(io::ErrorKind::AlreadyExists)
        } else {
            error
        }
    });
    ready(opened)
}

/// `handle.writeFile(content)`.
pub(super) fn write_to(handle: &mut File, content: &str) -> Ready<io::Result<()>> {
    ready(handle.write_all(content.as_bytes()))
}

/// `handle.close()`.
pub(super) fn close(handle: File) -> Ready<()> {
    drop(handle);
    ready(())
}

/// `writeFile(file, content, { mode: 0o600 })`.
pub(super) fn write_file(file: &str, content: &str) -> Ready<Result<(), WriteError>> {
    let mut options = OpenOptions::new();
    let opened = private(options.write(true).create(true).truncate(true)).open(named(file));
    // libuv reads Windows' refusal of a folder here so.
    #[cfg(windows)]
    let opened = opened.map_err(|error| match named(file).is_dir() {
        true => sb_log::node_fs::node_error("EISDIR"),
        false => error,
    });
    ready(opened.map_err(WriteError::Open).and_then(|mut handle| {
        handle
            .write_all(content.as_bytes())
            .map_err(WriteError::Write)
    }))
}

pub(super) fn rename(from: &str, to: &str) -> Ready<io::Result<()>> {
    let renamed = sb_log::node_fs::rename(from, to);
    #[cfg(feature = "test-hooks")]
    if renamed.is_ok() {
        super::hooks::renamed(from);
    }
    ready(renamed)
}

pub(super) fn link(from: &str, to: &str) -> Ready<io::Result<()>> {
    ready(fs::hard_link(named(from), named(to)))
}

pub(super) fn unlink(file: &str) -> Ready<io::Result<()>> {
    ready(sb_log::node_fs::remove_file(file))
}

pub(super) fn realpath(file: &str) -> Ready<io::Result<String>> {
    ready(sb_log::node_fs::canonicalize(file).map(|p| p.to_string_lossy().into_owned()))
}
