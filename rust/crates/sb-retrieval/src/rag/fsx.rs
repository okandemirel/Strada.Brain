//! The `node:fs` and `node:path` calls of the stores.

use std::fs;
use std::io::{self, Read, Write};

use sb_js::path;
use sb_log::node_fs;

use super::error::StoreError;

pub(crate) fn join(parts: &[&str]) -> String {
    #[cfg(not(windows))]
    return path::join(parts);
    #[cfg(windows)]
    return path::win32::join(parts);
}

/// `existsSync`.
pub(crate) fn exists(file: &str) -> bool {
    fs::metadata(file).is_ok()
}

/// Whether an open was refused only because it asked for a directory: Windows refuses it here,
/// while Node's open takes a directory and its read fails with `EISDIR`.
pub(crate) fn is_directory_refusal(error: &io::Error, file: &str) -> bool {
    cfg!(windows)
        && error.kind() == io::ErrorKind::PermissionDenied
        && fs::metadata(file).is_ok_and(|m| m.is_dir())
}

/// `readFileSync`.
pub(crate) fn read(file: &str) -> Result<Vec<u8>, StoreError> {
    let mut data = Vec::new();
    fs::File::open(file)
        .map_err(|error| {
            if is_directory_refusal(&error, file) {
                StoreError::fs(&node_fs::node_error("EISDIR"), "read")
            } else {
                StoreError::fs(&error, &format!("open '{file}'"))
            }
        })?
        .read_to_end(&mut data)
        .map_err(|error| StoreError::fs(&error, "read"))?;
    Ok(data)
}

/// `readFileSync(file, "utf-8")`: what is no UTF-8 is replaced.
pub(crate) fn read_text(file: &str) -> Result<String, StoreError> {
    read(file).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// `writeFileSync`.
pub(crate) fn write(file: &str, data: &[u8]) -> Result<(), StoreError> {
    fs::File::create(file)
        .map_err(|error| {
            // Of a directory Node says `EISDIR` on every system.
            let error = if is_directory_refusal(&error, file) {
                node_fs::node_error("EISDIR")
            } else {
                error
            };
            StoreError::fs(&error, &format!("open '{file}'"))
        })?
        .write_all(data)
        .map_err(|error| StoreError::fs(&error, "write"))
}

/// `mkdirSync(dir, { recursive: true })`.
pub(crate) fn make_dirs(dir: &str) -> Result<(), StoreError> {
    node_fs::make_dirs(std::path::Path::new(dir))
        .map_err(|error| StoreError::fs(&error, &format!("mkdir '{dir}'")))
}

/// `rmSync(file)`, which words what it is refused in its own way.
pub(crate) fn remove(file: &str) -> Result<(), StoreError> {
    fs::symlink_metadata(file)
        .map_err(|error| StoreError::fs(&error, &format!("lstat '{file}'")))?;
    fs::remove_file(file).map_err(|error| not_removed(&error, file))
}

fn not_removed(error: &io::Error, file: &str) -> StoreError {
    let reason = node_fs::reason(error);
    let (code, why) = match reason.split(':').next().unwrap_or_default() {
        "EPERM" => ("EPERM", "Operation not permitted:".to_owned()),
        "EACCES" => ("EACCES", "Permission denied:".to_owned()),
        _ => {
            let text = error.to_string();
            let text = text.split(" (os error").next().unwrap_or_default();
            ("", format!("Unknown error: {text}"))
        }
    };
    StoreError::Fs {
        code: code.to_owned(),
        message: format!("{code}, {why} '{file}'"),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_is_gone_is_missed_by_lstat() {
        let dir = sb_replay::TempDir::new().unwrap();
        let file = join(&[&dir.path(), "chunks.json"]);
        let error = remove(&file).unwrap_err();
        assert_eq!(error.code(), Some("ENOENT"));
        assert_eq!(
            error.to_string(),
            format!("ENOENT: no such file or directory, lstat '{file}'")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_refused_removal_is_worded_by_rm() {
        let said = |errno| {
            let error = not_removed(&io::Error::from_raw_os_error(errno), "/a/f");
            (error.code().unwrap().to_owned(), error.to_string())
        };
        let pair = |code: &str, text: &str| (code.to_owned(), text.to_owned());
        assert_eq!(
            said(1),
            pair("EPERM", "EPERM, Operation not permitted: '/a/f'")
        );
        assert_eq!(
            said(13),
            pair("EACCES", "EACCES, Permission denied: '/a/f'")
        );
        assert_eq!(
            said(30),
            pair("", ", Unknown error: Read-only file system '/a/f'")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_read_that_fails_after_the_open_says_read() {
        assert_eq!(
            read("/proc/self/mem").unwrap_err().to_string(),
            "EIO: i/o error, read"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_full_disk_fails_the_write_and_not_the_open() {
        assert_eq!(
            write("/dev/full", b"x").unwrap_err().to_string(),
            "ENOSPC: no space left on device, write"
        );
    }
}
