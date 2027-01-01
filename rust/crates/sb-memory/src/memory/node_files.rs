//! The `node:fs` calls of the migration and the file store, with Node's error messages.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use sb_contracts::AppError;
use sb_js::path;
use sb_log::node_fs;
use sb_rt::common::rename::{FsError, system_rename};

pub(crate) fn join(dir: &str, name: &str) -> String {
    path::join(&[dir, name])
}

pub(crate) fn exists(at: &str) -> bool {
    Path::new(at).exists()
}

pub(crate) fn fs_error(error: FsError) -> AppError {
    AppError {
        code: Some(error.code),
        ..AppError::new(error.message)
    }
}

fn check_path(at: &str) -> Result<(), FsError> {
    if at.contains('\0') {
        return Err(FsError {
            code: "ERR_INVALID_ARG_VALUE".to_owned(),
            message: node_fs::null_byte_path("path", at),
        });
    }
    Ok(())
}

/// `readFileSync(at)`.
pub(crate) fn read(at: &str) -> Result<Vec<u8>, FsError> {
    check_path(at)?;
    let mut file = File::open(at).map_err(|e| {
        // Windows refuses a directory here; Node's open takes it and its read fails.
        let directory = cfg!(windows)
            && e.kind() == std::io::ErrorKind::PermissionDenied
            && Path::new(at).is_dir();
        match directory {
            true => FsError::new(&node_fs::node_error("EISDIR"), "read"),
            false => FsError::new(&e, &format!("open '{at}'")),
        }
    })?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|e| FsError::new(&e, "read"))?;
    Ok(bytes)
}

/// `readFileSync(at, "utf-8")`: what is no UTF-8 becomes U+FFFD.
pub(crate) fn read_text(at: &str) -> Result<String, FsError> {
    Ok(String::from_utf8_lossy(&read(at)?).into_owned())
}

/// `writeFileSync(at, text)`.
pub(crate) fn write(at: &str, text: &str) -> Result<(), FsError> {
    check_path(at)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(at)
        .map_err(|e| {
            // Node names a directory opened for writing so on Windows too.
            let directory = cfg!(windows)
                && e.kind() == std::io::ErrorKind::PermissionDenied
                && Path::new(at).is_dir();
            let e = match directory {
                true => node_fs::node_error("EISDIR"),
                false => e,
            };
            FsError::new(&e, &format!("open '{at}'"))
        })?;
    file.write_all(text.as_bytes())
        .map_err(|e| FsError::new(&e, "write"))
}

pub(crate) fn rename(from: &str, to: &str) -> Result<(), FsError> {
    system_rename(from, to)
}

/// `mkdirSync(at, { recursive: true })`.
pub(crate) fn make_dirs(at: &str) -> Result<(), FsError> {
    check_path(at)?;
    node_fs::make_dirs(Path::new(at)).map_err(|e| {
        let reason = node_fs::reason(&e);
        FsError {
            code: reason.split(':').next().unwrap_or_default().to_owned(),
            message: format!("{reason}, mkdir '{at}'"),
        }
    })
}
