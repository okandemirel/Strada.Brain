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
    file.write_all(data).map_err(|e| FsError::new(&e, "write"))
}

/// `writeFileSync(path, data, { mode })`: the mode is that of a file this creates.
pub(crate) fn write_mode(path: &str, data: &[u8], mode: u32) -> Result<(), FsError> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, mode);
    let mut file = options.open(path).map_err(|e| at(&e, "open", path))?;
    file.write_all(data).map_err(|e| FsError::new(&e, "write"))
}

/// `chmodSync(path, mode)`.
pub(crate) fn chmod(path: &str, mode: u32) -> Result<(), FsError> {
    #[cfg(unix)]
    {
        let permissions = std::os::unix::fs::PermissionsExt::from_mode(mode);
        fs::set_permissions(path, permissions).map_err(|e| at(&e, "chmod", path))
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Ok(())
    }
}

/// `mkdirSync(path, { recursive: true })`.
pub(crate) fn mkdirs(path: &str) -> Result<(), FsError> {
    sb_log::node_fs::make_dirs(Path::new(path)).map_err(|e| at(&e, "mkdir", path))
}

/// What `rmSync` says of a removal the system refused: words of its own, and no code for a
/// failure it does not know.
fn not_removed(error: &io::Error, path: &str) -> FsError {
    let system = error.to_string();
    let words = system.split(" (os error").next().unwrap_or_default();
    let reason = sb_log::node_fs::reason(error);
    let code = match reason.split(':').next().unwrap_or_default() {
        known @ ("EPERM" | "EACCES" | "ENOTEMPTY" | "ENOTDIR") => known,
        _ => {
            return FsError {
                code: String::new(),
                message: format!(", Unknown error: {words} '{path}'"),
            };
        }
    };
    FsError {
        code: code.to_owned(),
        message: format!("{code}, {words}: '{path}'"),
    }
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
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(not_removed(&e, path)),
            _ => Ok(()),
        },
    }
}

/// `rmSync(path, { recursive: true, force: true })`.
pub(crate) fn rm_recursive(path: &str) -> Result<(), FsError> {
    let removed = match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        // Below a file there is nothing to remove.
        Err(e) if e.kind() == io::ErrorKind::NotADirectory => Ok(()),
        Err(e) => Err(e),
    };
    match removed {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(not_removed(&e, path)),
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

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_removal_is_worded_by_rm() {
        let said = |errno| {
            let error = not_removed(&io::Error::from_raw_os_error(errno), "/a/f");
            (error.code.to_string(), error.message)
        };
        let pair = |code: &str, text: &str| (code.to_owned(), text.to_owned());
        assert_eq!(
            said(libc::EACCES),
            pair("EACCES", "EACCES, Permission denied: '/a/f'")
        );
        assert_eq!(
            said(libc::EPERM),
            pair("EPERM", "EPERM, Operation not permitted: '/a/f'")
        );
        assert_eq!(
            said(libc::EROFS),
            pair("", ", Unknown error: Read-only file system '/a/f'")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_removal_the_system_refuses_is_worded_by_rm() {
        // Neither root nor the owner may remove it.
        let file = "/proc/self/stat";
        let want = format!("EPERM, Operation not permitted: '{file}'");
        assert_eq!(rm_force(file).unwrap_err().message, want);
        assert_eq!(rm_recursive(file).unwrap_err().message, want);
    }

    #[test]
    fn a_recursive_removal_below_a_file_finds_nothing_to_remove() {
        let dir = sb_replay::TempDir::new().unwrap();
        let file = dir.join("file");
        write(&file, b"x").unwrap();
        let below = format!("{file}/x");
        rm_recursive(&below).unwrap();
        assert_eq!(
            rm_force(&below).unwrap_err().message,
            format!("ENOTDIR: not a directory, lstat '{below}'")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_write_that_fails_names_no_path() {
        assert_eq!(
            write("/dev/full", b"x").unwrap_err().message,
            "ENOSPC: no space left on device, write"
        );
    }
}
