//! The `node:fs` calls of these files, with Node's error text.

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

use sb_rt::common::rename::FsError;

pub(crate) fn exists(path: &str) -> bool {
    fs::metadata(path).is_ok()
}

fn at(error: &io::Error, call: &str, path: &str) -> FsError {
    FsError::new(error, &format!("{call} '{path}'"))
}

/// `readFileSync(path)`.
pub(crate) fn read(path: &str) -> Result<Vec<u8>, FsError> {
    let mut file = fs::File::open(path).map_err(|e| at(&e, "open", path))?;
    let mut bytes = Vec::new();
    io::Read::read_to_end(&mut file, &mut bytes).map_err(|e| {
        let reason = sb_log::node_fs::reason(&e);
        let code = reason.split(':').next().unwrap_or_default().to_owned();
        FsError {
            code,
            message: format!("{reason}, read"),
        }
    })?;
    Ok(bytes)
}

/// `readFileSync(path, "utf8")`.
pub(crate) fn read_text(path: &str) -> Result<String, FsError> {
    read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// `writeFileSync(path, data)`.
pub(crate) fn write(path: &str, data: &[u8]) -> Result<(), FsError> {
    let mut file = fs::File::create(path).map_err(|e| at(&e, "open", path))?;
    file.write_all(data).map_err(|e| at(&e, "write", path))
}

/// `mkdirSync(path, { recursive: true })`.
pub(crate) fn mkdirs(path: &str) -> Result<(), FsError> {
    sb_log::node_fs::make_dirs(Path::new(path)).map_err(|e| at(&e, "mkdir", path))
}

/// `rmSync(path, { force: true })`.
pub(crate) fn rm_force(path: &str) -> Result<(), FsError> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(at(&e, "lstat", path)),
        Ok(found) if found.is_dir() => Err(FsError {
            code: "ERR_FS_EISDIR".to_owned(),
            message: format!("Path is a directory: rm returned EISDIR (is a directory) {path}"),
        }),
        Ok(_) => match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(at(&e, "unlink", path)),
            _ => Ok(()),
        },
    }
}

/// `rmSync(path, { recursive: true, force: true })`.
pub(crate) fn rm_recursive(path: &str) -> Result<(), FsError> {
    let removed = match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) => Err(e),
    };
    match removed {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(at(&e, "rm", path)),
        _ => Ok(()),
    }
}

/// `copyFileSync(from, to)` as libuv does it: a new file takes the source's mode, a file that
/// is the source is left alone, and a destination half written is removed.
pub(crate) fn copy_file(from: &str, to: &str) -> Result<(), FsError> {
    let fail = |e: io::Error| FsError::new(&e, &format!("copyfile '{from}' -> '{to}'"));
    let mut source = fs::File::open(from).map_err(fail)?;
    let found = source.metadata().map_err(fail)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
        options.mode(found.mode());
    }
    let mut destination = options.open(to).map_err(fail)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let there = destination.metadata().map_err(fail)?;
        if (there.dev(), there.ino()) == (found.dev(), found.ino()) {
            return Ok(());
        }
    }
    let copied = destination
        .set_len(0)
        .and_then(|()| destination.set_permissions(found.permissions()))
        .and_then(|()| io::copy(&mut source, &mut destination));
    copied.map(drop).map_err(|e| {
        let _ = fs::remove_file(to);
        fail(e)
    })
}

/// `stats.mtimeMs`.
#[cfg(unix)]
#[allow(clippy::cast_precision_loss)] // a file's time
pub(crate) fn mtime_ms(found: &fs::Metadata) -> f64 {
    use std::os::unix::fs::MetadataExt as _;
    found.mtime() as f64 * 1e3 + found.mtime_nsec() as f64 / 1e6
}

#[cfg(not(unix))]
pub(crate) fn mtime_ms(found: &fs::Metadata) -> f64 {
    let since = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH);
    found
        .modified()
        .ok()
        .and_then(|t| since(t).ok())
        .map_or(0.0, |d| d.as_secs_f64() * 1e3)
}

/// `statSync(path).mtimeMs`, nothing where it throws.
pub(crate) fn modified(path: &str) -> Option<f64> {
    fs::metadata(path).ok().map(|found| mtime_ms(&found))
}

/// The entries of `readdirSync(dir, { withFileTypes: true })`: name and type, in the order
/// Node lists them.
pub(crate) fn read_dir(dir: &str) -> io::Result<Vec<sb_js::dir::DirEntry>> {
    sb_js::dir::read_dir_sorted(dir)
}
